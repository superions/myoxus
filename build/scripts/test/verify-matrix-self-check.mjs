#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

import { createHash } from "node:crypto";
import { spawn } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { availableParallelism, tmpdir } from "node:os";
import path from "node:path";

import {
  selectSuites as selectMatrixSuites,
  validateMatrix as validateLoadedMatrix,
} from "./matrix-engine.mjs";
import {
  ALLOWED_EXECUTION_CLASSES,
  ALLOWED_TIERS,
  loadTestMatrix,
} from "./matrix-loader.mjs";
import {
  classifyBlockingResult,
  suiteExitCode,
} from "./matrix-result-policy.mjs";
import {
  executePlannedSuites,
  planExecutionPhases,
} from "./matrix-scheduler.mjs";
import { runWithProcessTreeTimeout } from "./process-tree-runner.mjs";
import { evaluateRuntimeBudget } from "./runtime-budget.mjs";
import {
  createVitestDiagnosticContract,
  VitestDiagnosticUsageError,
} from "./vitest-diagnostic-contract.mjs";

const repoRoot = path.resolve(import.meta.dirname, "../../..");
const loadedMatrix = loadTestMatrix(repoRoot);
validateLoadedMatrix(loadedMatrix);

function selectDryRun(options) {
  return selectMatrixSuites(loadedMatrix, options);
}

function verifyRuntimeBudgetTolerance() {
  const runtimeBudgets = JSON.parse(
    readFileSync(
      path.join(repoRoot, "build/test-matrix/runtime-budgets.json"),
      "utf8",
    ),
  );
  const tolerance = Number(
    runtimeBudgets.policy?.fluctuation_tolerance_percent,
  );
  if (tolerance !== 20) {
    throw new Error(
      `runtime fluctuation tolerance must be 20%, got ${tolerance}`,
    );
  }

  const equalThresholdBudget = {
    baseline_ms: 100,
    warn_budget_ms: 100,
    strict_budget_ms: 100,
  };
  const atBudget = evaluateRuntimeBudget(100, equalThresholdBudget, tolerance);
  const atToleranceCeiling = evaluateRuntimeBudget(
    120,
    equalThresholdBudget,
    tolerance,
  );
  const aboveToleranceCeiling = evaluateRuntimeBudget(
    121,
    equalThresholdBudget,
    tolerance,
  );
  if (atBudget?.status !== "within" || atBudget.strictExceeded) {
    throw new Error(
      "a runtime at the declared budget must remain within budget",
    );
  }
  if (
    atToleranceCeiling?.status !== "strict-fluctuation-tolerated" ||
    atToleranceCeiling.strictExceeded ||
    !atToleranceCeiling.toleratedFluctuation
  ) {
    throw new Error("a runtime exactly 20% above budget must be tolerated");
  }
  if (
    aboveToleranceCeiling?.status !== "strict-exceeded" ||
    !aboveToleranceCeiling.strictExceeded
  ) {
    throw new Error("a runtime more than 20% above budget must exceed strict");
  }

  const splitBudget = {
    baseline_ms: 50,
    warn_budget_ms: 100,
    strict_budget_ms: 1000,
  };
  if (
    evaluateRuntimeBudget(120, splitBudget, tolerance)?.status !==
      "warn-fluctuation-tolerated" ||
    evaluateRuntimeBudget(121, splitBudget, tolerance)?.status !==
      "warn-exceeded"
  ) {
    throw new Error(
      "the warning budget must use the same 20% fluctuation band",
    );
  }
}

function runNode(args) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
      cwd: repoRoot,
      stdio: ["ignore", "ignore", "inherit"],
    });
    child.once("error", reject);
    child.once("close", (status, signal) => {
      if (status === 0) resolve();
      else
        reject(
          new Error(`${args[0]} failed: status=${status} signal=${signal}`),
        );
    });
  });
}

function runNodeJson(args, env = process.env) {
  return new Promise((resolve, reject) => {
    let stdout = "";
    const child = spawn(process.execPath, args, {
      cwd: repoRoot,
      env,
      stdio: ["ignore", "pipe", "inherit"],
    });
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.once("error", reject);
    child.once("close", (status, signal) => {
      if (status !== 0) {
        reject(
          new Error(`${args[0]} failed: status=${status} signal=${signal}`),
        );
        return;
      }
      try {
        resolve(JSON.parse(stdout));
      } catch (error) {
        reject(new Error(`${args[0]} returned invalid JSON`, { cause: error }));
      }
    });
  });
}

function runNodeStatus(args, env = process.env) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
      cwd: repoRoot,
      env,
      stdio: "ignore",
    });
    child.once("error", reject);
    child.once("close", (status, signal) => resolve({ status, signal }));
  });
}

function runNodeCaptured(args, env = process.env) {
  return new Promise((resolve, reject) => {
    let stdout = "";
    let stderr = "";
    const child = spawn(process.execPath, args, {
      cwd: repoRoot,
      env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.stderr.on("data", (chunk) => {
      stderr += chunk;
    });
    child.once("error", reject);
    child.once("close", (status, signal) => {
      resolve({ status, signal, stdout, stderr });
    });
  });
}

async function verifyRuntimeSummaryContract() {
  const fixtureRoot = mkdtempSync(
    path.join(tmpdir(), "myoxus-runtime-summary-"),
  );
  const summaryScript = "build/scripts/test/summarize-runs.mjs";

  try {
    const missingInput = path.join(fixtureRoot, "missing-input");
    const noWriteReport = path.join(fixtureRoot, "no-write-report");
    const writtenReport = path.join(fixtureRoot, "written-report");
    const emptyInput = path.join(fixtureRoot, "empty-input");
    const validInput = path.join(fixtureRoot, "valid-input");
    const malformedInput = path.join(fixtureRoot, "malformed-input");
    mkdirSync(emptyInput);
    mkdirSync(validInput);
    mkdirSync(malformedInput);
    writeFileSync(
      path.join(validInput, "matrix-run-valid.json"),
      `${JSON.stringify({
        generatedAt: "2026-07-22T00:00:00.000Z",
        dryRun: false,
        selected: [{ id: "fixture.suite" }],
        results: [
          {
            id: "fixture.suite",
            status: "passed",
            elapsedMs: 42,
            exitCode: 0,
          },
        ],
      })}\n`,
    );
    writeFileSync(
      path.join(malformedInput, "matrix-run-invalid.json"),
      "{invalid-json\n",
    );

    const [missingPayload, , emptyPayload, validPayload, malformed] =
      await Promise.all([
        runNodeJson([
          summaryScript,
          "--input-dir",
          missingInput,
          "--report-dir",
          noWriteReport,
          "--json",
        ]),
        runNodeJson([
          summaryScript,
          "--input-dir",
          missingInput,
          "--report-dir",
          writtenReport,
          "--write-report",
          "--json",
        ]),
        runNodeJson([summaryScript, "--input-dir", emptyInput, "--json"]),
        runNodeJson([summaryScript, "--input-dir", validInput, "--json"]),
        runNodeCaptured([
          summaryScript,
          "--input-dir",
          malformedInput,
          "--json",
        ]),
      ]);
    if (
      missingPayload.suites?.length !== 0 ||
      existsSync(missingInput) ||
      existsSync(noWriteReport)
    ) {
      throw new Error(
        "a missing runtime input must be empty without creating input or report directories",
      );
    }
    const writtenJson = JSON.parse(
      readFileSync(
        path.join(writtenReport, "matrix-runtime-summary.json"),
        "utf8",
      ),
    );
    const writtenMarkdown = readFileSync(
      path.join(writtenReport, "matrix-runtime-summary.md"),
      "utf8",
    );
    if (
      writtenJson.suites?.length !== 0 ||
      !writtenMarkdown.includes("# Test Matrix Runtime Summary") ||
      existsSync(missingInput)
    ) {
      throw new Error(
        "--write-report must materialize an empty JSON/Markdown report without creating its missing input",
      );
    }
    if (emptyPayload.suites?.length !== 0) {
      throw new Error("an empty runtime input directory must yield suites: []");
    }
    if (
      validPayload.suites?.length !== 1 ||
      validPayload.suites[0]?.suite !== "fixture.suite" ||
      validPayload.suites[0]?.runs !== 1 ||
      validPayload.suites[0]?.passed !== 1
    ) {
      throw new Error("a valid runtime artifact must remain aggregatable");
    }
    if (
      malformed.status === 0 ||
      !malformed.stderr.includes("matrix-run-invalid.json")
    ) {
      throw new Error(
        "a malformed runtime artifact must fail and identify its artifact path",
      );
    }
  } finally {
    rmSync(fixtureRoot, { recursive: true, force: true });
  }
}

function verifySuiteSubsumption() {
  const embedSelection = selectDryRun({
    files: [
      "client/libs/core/src/editor/view-extensions/editor-view/doc-embed.spec.ts",
    ],
  });
  const embedIds = new Set(embedSelection.selected.map((suite) => suite.id));
  if (
    !embedIds.has("editor.annotations.vitest") ||
    embedIds.has("core.vitest")
  ) {
    throw new Error(
      "native embed consumers must select their desktop owner without broad Core UI tests",
    );
  }
  const changedSelection = selectDryRun({
    files: [
      "client/libs/core/src/modules/database/availability.spec.ts",
      "client/libs/core/src/desktop/pages/workspace/inbox/model.spec.ts",
      "client/libs/core/src/__tests__/calendar.spec.ts",
    ],
  });
  const i18nSelection = selectDryRun({
    files: ["client/libs/core/src/__tests__/i18n-quality.spec.ts"],
  });
  const explicitSelection = selectDryRun({
    suites: ["core.vitest", "core.database.vitest", "core.i18n-quality.vitest"],
  });
  const desktopPageSelection = selectDryRun({
    files: ["client/libs/core/src/desktop/pages/workspace/inbox/model.spec.ts"],
  });
  const templateDocSelection = selectDryRun({
    files: [
      "client/libs/core/src/modules/template-doc/services/template-doc.spec.ts",
    ],
  });

  const changedIds = new Set(
    changedSelection.selected.map((suite) => suite.id),
  );
  if (
    !changedIds.has("core.vitest") ||
    changedIds.has("core.database.vitest") ||
    changedIds.has("core.desktop-pages.vitest")
  ) {
    throw new Error(
      "broad changed-path Core selection must subsume focused Core owner Vitest scopes",
    );
  }

  const desktopPageIds = new Set(
    desktopPageSelection.selected.map((suite) => suite.id),
  );
  if (
    !desktopPageIds.has("core.desktop-pages.vitest") ||
    desktopPageIds.has("core.vitest")
  ) {
    throw new Error(
      "Desktop Pages specs must select core.desktop-pages.vitest without broad Core Vitest",
    );
  }

  const templateDocIds = new Set(
    templateDocSelection.selected.map((suite) => suite.id),
  );
  if (
    !templateDocIds.has("core.template-doc.vitest") ||
    templateDocIds.has("core.vitest")
  ) {
    throw new Error(
      "Template Doc specs must select core.template-doc.vitest without broad Core Vitest",
    );
  }

  const i18nIds = new Set(i18nSelection.selected.map((suite) => suite.id));
  if (!i18nIds.has("core.i18n-quality.vitest") || i18nIds.has("core.vitest")) {
    throw new Error(
      "the Core i18n quality spec must select its focused gate without broad Core Vitest",
    );
  }

  const explicitIds = new Set(
    explicitSelection.selected.map((suite) => suite.id),
  );
  if (
    !explicitIds.has("core.vitest") ||
    !explicitIds.has("core.database.vitest") ||
    !explicitIds.has("core.i18n-quality.vitest")
  ) {
    throw new Error(
      "explicit suite selection must override automatic subsumption",
    );
  }

  const adminCombinedSelection = selectDryRun({
    files: [
      "client/admin/workspaces/admin/src/modules/workspaces/index.spec.tsx",
      "client/admin/workspaces/admin/src/modules/templates/catalog-tab.spec.tsx",
      "client/admin/workspaces/admin/src/app.spec.tsx",
    ],
  });
  const adminSmokeDesignOnly = selectDryRun({
    files: [
      "tests/client/adminfrontend/e2e/tests/design/admin-redirects.spec.ts",
    ],
  });
  const adminSmokeConfigOnly = selectDryRun({
    files: [
      "tests/client/adminfrontend/e2e/tests/config/config-roundtrip.spec.ts",
    ],
  });
  const adminSmokeCombined = selectDryRun({
    files: [
      "tests/client/adminfrontend/e2e/tests/design/admin-redirects.spec.ts",
      "tests/client/adminfrontend/e2e/playwright.config.ts",
    ],
  });
  const webFlowDatabaseOnly = selectDryRun({
    files: ["tests/client/webfrontend/flow/tests/database/tasks.spec.ts"],
  });
  const webFlowCombinedSelection = selectDryRun({
    files: [
      "tests/client/webfrontend/flow/tests/doc-versioning/doc-versioning-web.spec.ts",
      "tests/client/webfrontend/flow/tests/database/tasks.spec.ts",
      "tests/client/webfrontend/flow/playwright.config.ts",
    ],
  });
  const coreComponentsSelection = selectDryRun({
    files: [
      "client/libs/core/src/components/explorer/docs-view/doc-list-item.spec.tsx",
    ],
  });
  const coreModulesDocsSelection = selectDryRun({
    files: [
      "client/libs/core/src/modules/pdf-export/services/pdf-export.spec.ts",
    ],
  });
  const coreModulesWorkspaceSelection = selectDryRun({
    files: ["client/libs/core/src/modules/server/services/server.spec.ts"],
  });
  const browserAdapterSelection = selectDryRun({
    files: [
      "client/libs/core/src/modules/workbench/view/__tests__/browser-adapter.spec.ts",
    ],
  });
  const rustDomainManifestSelection = selectDryRun({
    files: [
      "server/crates/domain/Cargo.toml",
      "server/crates/domain/src/lib.rs",
    ],
  });
  const rustRenderingManifestSelection = selectDryRun({
    files: [
      "server/crates/domain/Cargo.toml",
      "server/crates/public_render/src/lib.rs",
    ],
  });

  const adminCombinedIds = new Set(
    adminCombinedSelection.selected.map((suite) => suite.id),
  );
  if (
    !adminCombinedIds.has("admin.vitest") ||
    adminCombinedIds.has("admin.workspaces.vitest") ||
    adminCombinedIds.has("admin.templates.vitest")
  ) {
    throw new Error(
      "broad Admin selection must subsume focused Admin module Vitest scopes",
    );
  }

  const adminSmokeDesignIds = new Set(
    adminSmokeDesignOnly.selected.map((suite) => suite.id),
  );
  if (
    !adminSmokeDesignIds.has("admin.smoke.design") ||
    adminSmokeDesignIds.has("admin.smoke")
  ) {
    throw new Error(
      "Admin design E2E specs must select admin.smoke.design without broad admin.smoke",
    );
  }

  const adminSmokeConfigIds = new Set(
    adminSmokeConfigOnly.selected.map((suite) => suite.id),
  );
  if (
    !adminSmokeConfigIds.has("admin.smoke.config") ||
    adminSmokeConfigIds.has("admin.smoke") ||
    adminSmokeConfigIds.has("admin.smoke.design")
  ) {
    throw new Error(
      "Admin config E2E specs must select admin.smoke.config without broad admin.smoke or design fresh-setup stack",
    );
  }

  const adminSmokeCombinedIds = new Set(
    adminSmokeCombined.selected.map((suite) => suite.id),
  );
  if (
    !adminSmokeCombinedIds.has("admin.smoke") ||
    adminSmokeCombinedIds.has("admin.smoke.design")
  ) {
    throw new Error("admin.smoke must subsume focused admin.smoke.* slices");
  }

  const webFlowDatabaseIds = new Set(
    webFlowDatabaseOnly.selected.map((suite) => suite.id),
  );
  if (
    !webFlowDatabaseIds.has("web.flow.database") ||
    webFlowDatabaseIds.has("web.flow")
  ) {
    throw new Error(
      "Web Flow database specs must select web.flow.database without broad web.flow",
    );
  }

  const webFlowCombinedIds = new Set(
    webFlowCombinedSelection.selected.map((suite) => suite.id),
  );
  if (
    !webFlowCombinedIds.has("web.flow") ||
    webFlowCombinedIds.has("web.document-history") ||
    webFlowCombinedIds.has("web.flow.database")
  ) {
    throw new Error(
      "web.flow must subsume web.document-history and focused web.flow.* slices",
    );
  }

  for (const [label, sel, expected] of [
    ["Core components", coreComponentsSelection, "core.components.vitest"],
    ["Core docs modules", coreModulesDocsSelection, "core.modules-docs.vitest"],
    [
      "Core workspace modules",
      coreModulesWorkspaceSelection,
      "core.modules-workspace.vitest",
    ],
  ]) {
    const ids = new Set(sel.selected.map((suite) => suite.id));
    if (!ids.has(expected) || ids.has("core.vitest")) {
      throw new Error(
        `${label} specs must select ${expected} without broad Core Vitest`,
      );
    }
  }

  const browserAdapterIds = new Set(
    browserAdapterSelection.selected.map((suite) => suite.id),
  );
  if (
    !browserAdapterIds.has("editor.annotations.vitest") ||
    browserAdapterIds.has("core.modules-workspace.vitest") ||
    browserAdapterIds.has("core.vitest")
  ) {
    throw new Error(
      "browser-adapter.spec.ts must stay owned by editor.annotations.vitest without broader Core suites",
    );
  }

  const rustDomainIds = new Set(
    rustDomainManifestSelection.selected.map((suite) => suite.id),
  );
  if (
    !rustDomainIds.has("server.rust.unit") ||
    rustDomainIds.has("server.domain.unit")
  ) {
    throw new Error(
      "server.rust.unit must subsume pure --lib server owner unit suites",
    );
  }

  const rustRenderingIds = new Set(
    rustRenderingManifestSelection.selected.map((suite) => suite.id),
  );
  if (
    !rustRenderingIds.has("server.rust.unit") ||
    !rustRenderingIds.has("server.rendering.unit")
  ) {
    throw new Error(
      "server.rust.unit must not subsume server.rendering.unit because it runs the standalone public_render html target",
    );
  }
}

function verifyRustChangedPathSelection() {
  const ownerCases = [
    ["server/crates/api/src/lib.rs", "server.api.unit"],
    ["server/crates/domain/src/lib.rs", "server.domain.unit"],
    ["server/crates/infrastructure/src/lib.rs", "server.infrastructure.unit"],
    ["server/crates/mcp/src/lib.rs", "server.mcp.unit"],
    ["server/crates/pdf_export/src/lib.rs", "server.rendering.unit"],
    ["server/crates/doc_pipeline/src/lib.rs", "server.document.unit"],
    ["server/crates/okf/src/lib.rs", "server.okf.unit"],
    [
      "server/crates/workspace_import/src/lib.rs",
      "server.workspace-import.unit",
    ],
    ["server/crates/worker/src/lib.rs", "server.worker.redis"],
    ["server/crates/cli/src/main.rs", "server.cli.integration"],
  ];
  for (const [file, expectedSuite] of ownerCases) {
    const sourceIds = new Set(
      selectDryRun({ files: [file] }).selected.map((suite) => suite.id),
    );
    if (
      !sourceIds.has(expectedSuite) ||
      sourceIds.has("server.rust.unit") ||
      sourceIds.has("server.rust.check")
    ) {
      throw new Error(
        `${file} must select ${expectedSuite} without whole-workspace Rust gates`,
      );
    }
  }
  const manifestIds = new Set(
    selectDryRun({ files: ["server/crates/domain/Cargo.toml"] }).selected.map(
      (suite) => suite.id,
    ),
  );
  if (
    !manifestIds.has("server.rust.unit") ||
    !manifestIds.has("server.rust.check")
  ) {
    throw new Error(
      "Cargo manifest changes must retain both unit-target and workspace/binary compile coverage",
    );
  }
}

function verifyClientNativeRustOwnership() {
  const { suites, pathRules: rules } = loadTestMatrix(repoRoot);
  const requiredSelectors = [
    "Cargo.toml",
    "Cargo.lock",
    "client/apps/mobile-native/**",
    "client/libs/doc-indexer/**",
    "client/libs/local-store/storage/**",
  ];

  const assertOwner = (candidate, rule) => {
    if (!candidate) {
      throw new Error("client.native.rust suite is required");
    }
    if (!rule || !rule.select_suites?.includes("client.native.rust")) {
      throw new Error("client.native.rust path rule is required");
    }
    const selectors = new Set(candidate.changed_path_selectors ?? []);
    const paths = new Set(rule.paths ?? []);
    for (const selector of requiredSelectors) {
      if (!selectors.has(selector) || !paths.has(selector)) {
        throw new Error(
          `client.native.rust must own native selector ${selector}`,
        );
      }
    }
  };

  const owner = suites.find((suite) => suite.id === "client.native.rust");
  const ownerRule = rules.find((rule) => rule.id === "client-native-rust");
  assertOwner(owner, ownerRule);

  // Prove the ownership assertion is fail-closed instead of merely checking
  // today's positive fixture.
  const missingRootLock = {
    ...owner,
    changed_path_selectors: owner.changed_path_selectors.filter(
      (selector) => selector !== "Cargo.lock",
    ),
  };
  try {
    assertOwner(missingRootLock, ownerRule);
    throw new Error(
      "client.native.rust accepted a missing Cargo.lock selector",
    );
  } catch (error) {
    if (!String(error).includes("native selector Cargo.lock")) throw error;
  }
}

function verifyGraphqlChangedPathSelection() {
  const fetcher = selectDryRun({
    files: ["client/libs/graphql/src/transport.ts"],
  });
  const codegen = selectDryRun({
    files: ["client/libs/graphql/codegen.mjs"],
  });
  const serverSchema = selectDryRun({
    files: ["server/crates/api/src/graphql/mod.rs"],
  });
  const document = selectDryRun({
    files: [
      "client/libs/graphql/src/graphql/operations/workspaces-and-server.gql",
    ],
  });
  const generated = selectDryRun({
    files: ["client/libs/graphql/src/operations.ts"],
  });
  const fetcherIds = new Set(fetcher.selected.map((suite) => suite.id));
  if (
    !fetcherIds.has("graphql.client.vitest") ||
    !fetcherIds.has("graphql.client.typecheck") ||
    fetcherIds.has("graphql.codegen.stack") ||
    fetcherIds.has("core.typecheck") ||
    fetcherIds.has("admin.typecheck")
  ) {
    throw new Error(
      "GraphQL transport changes must stay package-scoped without codegen or Core/Admin consumers",
    );
  }
  const codegenIds = new Set(codegen.selected.map((suite) => suite.id));
  for (const expected of [
    "graphql.client.vitest",
    "graphql.client.typecheck",
    "graphql.codegen.stack",
    "core.typecheck",
    "admin.typecheck",
  ]) {
    if (!codegenIds.has(expected)) {
      throw new Error(`GraphQL codegen tooling must select ${expected}`);
    }
  }
  const serverIds = new Set(serverSchema.selected.map((suite) => suite.id));
  if (
    !serverIds.has("graphql.codegen.stack") ||
    !serverIds.has("server.api.unit") ||
    serverIds.has("core.typecheck") ||
    serverIds.has("admin.typecheck") ||
    serverIds.has("graphql.client.vitest")
  ) {
    throw new Error(
      "server GraphQL source must select API ownership and live codegen without unchanged client consumers",
    );
  }
  for (const [label, selection] of [
    ["GraphQL document", document],
    ["generated GraphQL client", generated],
  ]) {
    const ids = new Set(selection.selected.map((suite) => suite.id));
    for (const expected of [
      "graphql.client.vitest",
      "graphql.client.typecheck",
      "graphql.codegen.stack",
      "core.typecheck",
      "admin.typecheck",
    ]) {
      if (!ids.has(expected)) {
        throw new Error(`${label} must select ${expected}`);
      }
    }
  }
}

function verifyAdminChangedPathSelection() {
  const cases = [
    [
      "client/admin/workspaces/admin/src/modules/workspaces/index.spec.tsx",
      "admin.workspaces.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/git-sync/policy-tab.spec.tsx",
      "admin.git-sync.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/pdf-export/components/upload-template-dialog.spec.tsx",
      "admin.pdf-export.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/templates/catalog-tab.spec.tsx",
      "admin.templates.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/typography/__tests__/hierarchy-tab.spec.tsx",
      "admin.appearance.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/documents/components/overview-tab.spec.tsx",
      "admin.documents.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/config-wizard/index.spec.tsx",
      "admin.config-wizard.vitest",
    ],
    [
      "client/admin/workspaces/admin/src/modules/settings/config-form-fields.spec.tsx",
      "admin.settings.vitest",
    ],
  ];
  for (const [file, expectedSuite] of cases) {
    const ids = new Set(
      selectDryRun({ files: [file] }).selected.map((suite) => suite.id),
    );
    if (
      !ids.has(expectedSuite) ||
      !ids.has("admin.typecheck") ||
      ids.has("admin.vitest")
    ) {
      throw new Error(
        `${file} must select ${expectedSuite} and Admin typecheck without broad Admin Vitest`,
      );
    }
  }

  const adminConfig = readFileSync(
    path.join(repoRoot, "client/admin/vitest.config.mts"),
    "utf8",
  );
  if (adminConfig.includes("client/libs/core/src/**/__tests__")) {
    throw new Error(
      "Admin Vitest must not execute Core-owned tests already covered by Core suites",
    );
  }
}

function verifyFastTierSelection() {
  const selection = selectDryRun({ tiers: ["fast"] });
  const selected = new Set(selection.selected.map((suite) => suite.id));
  const pathOwnedSuites = [
    "admin.queue.vitest",
    "admin.organization.vitest",
    "admin.workspaces.vitest",
    "admin.git-sync.vitest",
    "admin.pdf-export.vitest",
    "admin.templates.vitest",
    "admin.appearance.vitest",
    "admin.documents.vitest",
    "admin.config-wizard.vitest",
    "admin.settings.vitest",
    "storage.vitest",
    "core.i18n-quality.vitest",
    "core.database.vitest",
    "core.desktop-pages.vitest",
    "core.desktop-dialogs.vitest",
    "core.editor.vitest",
    "core.template-doc.vitest",
    "core.components.vitest",
    "core.modules-docs.vitest",
    "core.modules-workspace.vitest",
    "web.vitest",
    "virgultum.store.vitest",
    "virgultum.std.vitest",
    "virgultum.mermaid.vitest",
    "ui-facade.vitest",
    "branding.vitest",
    "server.api.unit",
    "server.domain.unit",
    "server.infrastructure.unit",
    "server.mcp.unit",
    "server.rendering.unit",
    "server.document.unit",
    "server.okf.unit",
    "electron.vitest",
  ];
  const leaked = pathOwnedSuites.filter((id) => selected.has(id));
  if (leaked.length > 0) {
    throw new Error(
      `generic fast tier must not execute changed-path owner suites: ${leaked.join(", ")}`,
    );
  }
}

function verifyStandardCargoProfiles() {
  const rootManifest = readFileSync(path.join(repoRoot, "Cargo.toml"), "utf8");
  const serverManifest = readFileSync(
    path.join(repoRoot, "server/Cargo.toml"),
    "utf8",
  );
  const runner = readFileSync(
    path.join(repoRoot, "build/scripts/test/run.mjs"),
    "utf8",
  );
  const quickScript = readFileSync(
    path.join(repoRoot, "build/scripts/test/api-integration-quick.sh"),
    "utf8",
  );
  const profileContract =
    /\[profile\.dev\]\s+debug\s*=\s*0\s+strip\s*=\s*"debuginfo"[\s\S]*?\[profile\.test\]\s+debug\s*=\s*0\s+strip\s*=\s*"debuginfo"/;
  if (
    !profileContract.test(rootManifest) ||
    !profileContract.test(serverManifest)
  ) {
    throw new Error(
      "root and server standard dev/test Cargo profiles must omit debug information",
    );
  }
  if (
    !runner.includes('CARGO_PROFILE_DEV_DEBUG: "0"') ||
    !runner.includes('CARGO_PROFILE_TEST_DEBUG: "0"')
  ) {
    throw new Error(
      "matrix Rust commands must force the shared no-debug standard profile",
    );
  }
  if (quickScript.includes("CARGO_PROFILE_TEST_DEBUG")) {
    throw new Error(
      "API quick must not create a wrapper-local Cargo profile distinct from the repository standard",
    );
  }

  const { suites } = loadTestMatrix(repoRoot);
  const qualitySuite = suites.find(
    (suite) => suite.id === "test.quality-ratchet",
  );
  if (qualitySuite?.command.includes(">/dev/null")) {
    throw new Error(
      "blocking quality gates must expose actionable findings in matrix output",
    );
  }
}

async function verifyQualityScannerSemantics() {
  const fixtureRoot = mkdtempSync(
    path.join(tmpdir(), "myoxus-quality-scanner-"),
  );
  try {
    writeFileSync(
      path.join(fixtureRoot, "transport.spec.ts"),
      [
        "if (!response.ok()) throw new Error('request failed');",
        "assert.ok(value);",
      ].join("\n"),
    );
    const result = await runNodeJson([
      "build/scripts/ci/audit-test-quality.mjs",
      "--json",
      "--scan-root",
      fixtureRoot,
    ]);
    const bareOk = result.findings.filter(
      (finding) => finding.pattern === "bare_ok",
    );
    if (
      result.totals?.bare_ok !== 1 ||
      bareOk.length !== 1 ||
      !bareOk[0].text.includes("assert.ok(value)")
    ) {
      throw new Error(
        "quality scanner must flag assert.ok without misclassifying response.ok()",
      );
    }
  } finally {
    rmSync(fixtureRoot, { recursive: true, force: true });
  }
}

function verifyApiQuickCompileBoundary() {
  const quickScript = readFileSync(
    path.join(repoRoot, "build/scripts/test/api-integration-quick.sh"),
    "utf8",
  );
  const quickTarget = readFileSync(
    path.join(repoRoot, "server/crates/api/tests/integration_quick.rs"),
    "utf8",
  );
  const declaredTestModules = [
    ...quickTarget.matchAll(
      /#\[path = "(?!support\/)([^"]+)"\]\s+mod\s+[A-Za-z0-9_]+;/g,
    ),
  ].map((match) => match[1]);
  const groups = JSON.parse(
    readFileSync(
      path.join(repoRoot, "build/test-matrix/api-standard-filters.json"),
      "utf8",
    ),
  );
  const exactFilters = Object.values(groups).flat();
  if (
    !quickScript.includes("--test integration_quick") ||
    quickScript.includes("--test integration ")
  ) {
    throw new Error(
      "the API quick wrapper must execute only the dedicated integration_quick target",
    );
  }
  // Assignment changes must preserve the complete reviewed standard inventory.
  // This fingerprint protects names, not a minimum count that replacements could satisfy.
  if (
    new Set(exactFilters).size !== exactFilters.length ||
    createHash("sha256")
      .update([...exactFilters].sort().join("\n"))
      .digest("hex") !==
      "ad6d623f1bb9e1b35a40aece7856328f84ec67674233bdc7c21b7cdaa56e2efd"
  ) {
    throw new Error(
      "API standard assignment lost, duplicated or replaced an existing test",
    );
  }
  if (declaredTestModules.length !== 42 || exactFilters.length !== 87) {
    throw new Error(
      `API quick compile boundary drifted: modules=${declaredTestModules.length}, filters=${exactFilters.length}`,
    );
  }
  if (
    !quickScript.includes("stack-up.sh") ||
    !quickScript.includes("stack-down.sh")
  ) {
    throw new Error(
      "the API quick wrapper must own isolated test-service provisioning and cleanup",
    );
  }
}

function verifyMatrixResultPolicy() {
  for (const [result, budgetFailure, expected] of [
    [{ status: 101, timedOut: false }, true, 101],
    [{ status: 0, timedOut: false }, true, 125],
    [{ status: 0, timedOut: false }, false, 0],
    [{ status: null, timedOut: false }, true, 1],
    [{ status: 101, timedOut: true }, true, 124],
  ]) {
    if (suiteExitCode(result, budgetFailure) !== expected) {
      throw new Error(
        "command failures and timeouts must take priority over runtime-budget failures",
      );
    }
  }
  const runtimeFailure = classifyBlockingResult({ exitCode: 125 }, "blocking");
  const productFailure = classifyBlockingResult({ exitCode: 1 }, "blocking");
  if (!runtimeFailure.shouldContinue || runtimeFailure.exitCode !== 125) {
    throw new Error(
      "strict runtime-budget failures must remain failing without aborting evidence collection",
    );
  }
  if (productFailure.shouldContinue || productFailure.exitCode !== 1) {
    throw new Error(
      "blocking product/test failures must still stop the selected matrix",
    );
  }
}

async function verifyTimeoutProcessTree() {
  const result = await runWithProcessTreeTimeout(
    "bash",
    ["-lc", "bash -c 'trap \"\" TERM; while :; do sleep 1; done' & wait"],
    {
      timeoutMs: 100,
      killGraceMs: 100,
      stdio: "ignore",
    },
  );

  if (!result.timedOut || result.status !== 124 || !result.pid) {
    throw new Error(
      `expected process-tree timeout status 124, got status=${result.status} signal=${result.signal}`,
    );
  }

  try {
    process.kill(-result.pid, 0);
    throw new Error(`timed-out process group ${result.pid} is still alive`);
  } catch (error) {
    if (error?.code !== "ESRCH") throw error;
  }
}

async function verifyCargoDiagnosticContract() {
  const cargoConfig = readFileSync(
    path.join(repoRoot, ".cargo/config.toml"),
    "utf8",
  );
  if (
    !/^\[build\]$/m.test(cargoConfig) ||
    !/^jobs[ \t]*=[ \t]*8[ \t]*$/m.test(cargoConfig) ||
    !/^incremental[ \t]*=[ \t]*false[ \t]*$/m.test(cargoConfig)
  ) {
    throw new Error(
      "repository Cargo defaults must cap jobs at eight and disable incremental state",
    );
  }

  const defaultEnvironment = { ...process.env };
  delete defaultEnvironment.CARGO_BUILD_JOBS;
  const diagnosticArguments = [
    "build/scripts/test/run-cargo-diagnostic.mjs",
    "--timeout-seconds",
    "17",
    "--dry-run",
    "--json",
    "--",
    "check",
    "--manifest-path",
    "server/Cargo.toml",
    "-p",
    "myoxus-api",
  ];
  const approvedJobs = String(Math.min(24, availableParallelism()));
  const fixture = mkdtempSync(path.join(tmpdir(), "myoxus-cargo-jobs-"));
  try {
    writeFileSync(
      path.join(fixture, "cargo"),
      '#!/bin/sh\nprintf "%s\\n" "$CARGO_BUILD_JOBS"\n',
      { mode: 0o755 },
    );
    const invalidJobValues = [
      "0",
      "-1",
      "1.5",
      "invalid",
      String(availableParallelism() + 1),
    ];
    const [diagnostic, configured, execution, override, ...invalidResults] =
      await Promise.all([
        runNodeJson(diagnosticArguments, defaultEnvironment),
        runNodeJson(diagnosticArguments, {
          ...defaultEnvironment,
          CARGO_BUILD_JOBS: approvedJobs,
        }),
        runNodeCaptured(
          ["build/scripts/test/run-cargo-diagnostic.mjs", "--", "check"],
          {
            ...defaultEnvironment,
            PATH: `${fixture}${path.delimiter}${process.env.PATH}`,
            CARGO_BUILD_JOBS: approvedJobs,
          },
        ),
        runNodeStatus([
          "build/scripts/test/run-cargo-diagnostic.mjs",
          "--dry-run",
          "--",
          "check",
          "--jobs=24",
          "--manifest-path",
          "server/Cargo.toml",
        ]),
        ...invalidJobValues.map((jobs) =>
          runNodeStatus(diagnosticArguments, {
            ...defaultEnvironment,
            CARGO_BUILD_JOBS: jobs,
          }),
        ),
      ]);
    if (
      diagnostic.command !== "cargo" ||
      diagnostic.cwd !== repoRoot ||
      diagnostic.timeoutSeconds !== 17 ||
      diagnostic.environment?.CARGO_BUILD_JOBS !== "8" ||
      diagnostic.environment?.CARGO_INCREMENTAL !== "0" ||
      diagnostic.args?.join(" ") !==
        "check --manifest-path server/Cargo.toml -p myoxus-api"
    ) {
      throw new Error("bounded Cargo diagnostic dry-run contract drifted");
    }
    if (
      configured.environment?.CARGO_BUILD_JOBS !== approvedJobs ||
      configured.environment?.CARGO_INCREMENTAL !== "0" ||
      configured.timeoutSeconds !== diagnostic.timeoutSeconds
    ) {
      throw new Error(
        "host Cargo job setting must survive without weakening timeouts",
      );
    }
    if (execution.status !== 0 || execution.stdout.trim() !== approvedJobs) {
      throw new Error(
        "executed Cargo must receive the approved host job count",
      );
    }
    invalidJobValues.forEach((jobs, index) => {
      const invalid = invalidResults[index];
      if (invalid.status !== 2 || invalid.signal !== null) {
        throw new Error(
          `invalid host Cargo job count ${jobs} must be rejected`,
        );
      }
    });
    if (override.status !== 2 || override.signal !== null) {
      throw new Error(
        `bounded Cargo diagnostics must reject job overrides with exit 2; status=${override.status} signal=${override.signal}`,
      );
    }
  } finally {
    rmSync(fixture, { recursive: true, force: true });
  }
}

function verifyApiStandardRouting() {
  const cases = [
    ["server/crates/api/src/handlers/health.rs", ["api"]],
    ["server/crates/api/src/git_sync_engine/runner.rs", ["api", "git-sync"]],
    ["server/crates/api/src/graphql/auth/calendar.rs", ["api", "calendar"]],
    [
      "server/crates/api/src/lib.rs",
      [
        "api",
        "auth",
        "config",
        "calendar",
        "git-sync",
        "organization",
        "documents",
        "storage",
      ],
    ],
    [
      "server/crates/api/src/git_sync_engine/runner.rs,server/crates/api/src/graphql/auth/calendar.rs",
      ["api", "git-sync", "calendar"],
    ],
  ];
  for (const [files, expectedGroups] of cases) {
    const result = selectDryRun({ files: files.split(",") });
    const actual = result.selected
      .filter((suite) =>
        suite.command.startsWith(
          "bash build/scripts/test/api-integration-quick.sh",
        ),
      )
      .map((suite) =>
        suite.id === "api.integration.quick" ? "api" : suite.id.split(".")[1],
      )
      .sort();
    if (JSON.stringify(actual) !== JSON.stringify([...expectedGroups].sort())) {
      throw new Error(
        `API standard routing for ${files}: got ${actual}, expected ${expectedGroups}`,
      );
    }
  }
}

async function verifyVitestDiagnosticContract() {
  const diagnostic = createVitestDiagnosticContract([
    "run",
    "client/libs/core/src/modules/database/model.spec.ts",
  ]);
  if (
    diagnostic.command !== "node (installed Vitest CLI)" ||
    diagnostic.matrixSuiteId !== null ||
    diagnostic.timeoutSeconds !== 300 ||
    diagnostic.args?.join(" ") !==
      "run client/libs/core/src/modules/database/model.spec.ts --maxWorkers=8"
  ) {
    throw new Error("bounded Vitest diagnostic dry-run contract drifted");
  }

  try {
    createVitestDiagnosticContract([
      "run",
      "client/libs/core/src/modules/database/model.spec.ts",
      "--maxWorkers=9",
    ]);
    throw new Error("bounded Vitest diagnostics accepted nine workers");
  } catch (error) {
    if (!(error instanceof VitestDiagnosticUsageError)) throw error;
  }

  const packageJson = JSON.parse(
    readFileSync(path.join(repoRoot, "package.json"), "utf8"),
  );
  if (
    packageJson.scripts?.vitest !==
    "node build/scripts/test/run-vitest-diagnostic.mjs"
  ) {
    throw new Error("yarn vitest must route through the bounded diagnostic");
  }
}

async function verifyViteToolchainAndVirgultumIntegrationSelection() {
  // Keep one real CLI dry-run subprocess round-trip to cover CLI flags, JSON
  // pipe draining, and executionPlan emission end-to-end.
  const rootConfigPlan = await runNodeJson([
    "build/scripts/test/run.mjs",
    "--files",
    "vitest.config.mts",
    "--dry-run",
    "--json",
  ]);
  const integrationSpecPlan = selectDryRun({
    files: [
      "virgultum/integration-test/src/__tests__/canvas/dom-renderer.spec.ts",
    ],
  });
  const integrationConfigPlan = selectDryRun({
    files: ["virgultum/integration-test/vitest.config.ts"],
  });
  const bpmnIntegrationPlan = selectDryRun({
    files: ["virgultum/integration-test/src/__tests__/main/bpmn-block.spec.ts"],
  });
  const combinedBpmnPlan = selectDryRun({
    files: [
      "virgultum/integration-test/src/__tests__/main/bpmn-block.spec.ts",
      "virgultum/integration-test/src/__tests__/canvas/dom-renderer.spec.ts",
    ],
  });

  if (
    !rootConfigPlan.executionPlan ||
    !Array.isArray(rootConfigPlan.executionPlan.parallelWave) ||
    !Array.isArray(rootConfigPlan.executionPlan.serialQueue)
  ) {
    throw new Error("run.mjs --dry-run --json must emit executionPlan");
  }

  const rootConfigIds = new Set(rootConfigPlan.selected.map((s) => s.id));
  if (
    !rootConfigIds.has("frontend.toolchain.vite") ||
    rootConfigIds.has("virgultum.integration.browser")
  ) {
    throw new Error(
      "vitest.config.mts must select frontend.toolchain.vite without Virgultum browser integration specs",
    );
  }

  const integrationSpecIds = new Set(
    integrationSpecPlan.selected.map((s) => s.id),
  );
  if (
    !integrationSpecIds.has("virgultum.integration.browser") ||
    integrationSpecIds.has("frontend.toolchain.vite") ||
    integrationSpecIds.has("virgultum.vitest")
  ) {
    throw new Error(
      "Virgultum integration spec must select virgultum.integration.browser without toolchain or broad unit suites",
    );
  }

  const integrationConfigIds = new Set(
    integrationConfigPlan.selected.map((s) => s.id),
  );
  if (
    !integrationConfigIds.has("frontend.toolchain.vite") ||
    !integrationConfigIds.has("virgultum.integration.browser")
  ) {
    throw new Error(
      "virgultum/integration-test/vitest.config.ts must select both frontend.toolchain.vite and virgultum.integration.browser",
    );
  }

  const bpmnIntegrationIds = new Set(
    bpmnIntegrationPlan.selected.map((s) => s.id),
  );
  if (
    !bpmnIntegrationIds.has("bpmn.integration") ||
    bpmnIntegrationIds.has("virgultum.integration.browser")
  ) {
    throw new Error(
      "bpmn-block.spec.ts must keep its narrow bpmn.integration owner without selecting the broad Virgultum browser integration suite",
    );
  }

  const combinedBpmnIds = new Set(combinedBpmnPlan.selected.map((s) => s.id));
  if (
    !combinedBpmnIds.has("virgultum.integration.browser") ||
    combinedBpmnIds.has("bpmn.integration")
  ) {
    throw new Error(
      "virgultum.integration.browser must subsume bpmn.integration when both are selected",
    );
  }
}

function verifyDomainLayoutAndExecutionClasses() {
  const { owners, suites, domainManifests } = loadedMatrix;
  if (domainManifests.length !== Object.keys(owners).length) {
    throw new Error("every owner domain must have one matrix domain file");
  }
  for (const suite of suites) {
    if (!ALLOWED_TIERS.has(suite.tier)) {
      throw new Error(`${suite.id} has unknown tier ${suite.tier}`);
    }
    if (!ALLOWED_EXECUTION_CLASSES.has(suite.execution_class)) {
      throw new Error(
        `${suite.id} has unknown execution_class ${suite.execution_class}`,
      );
    }
  }
  const browserSmokeSelection = selectDryRun({
    tiers: ["browser-smoke"],
    includeManual: true,
  });
  const smokeIds = new Set(
    browserSmokeSelection.selected.map((suite) => suite.id),
  );
  if (smokeIds.has("mobile.browser.manual")) {
    throw new Error(
      "mobile.browser.manual must stay in browser-manual, not browser-smoke",
    );
  }
}

async function verifyParallelSchedulerContract() {
  const fixtureSuites = [
    {
      id: "guard.a",
      execution_class: "light-parallel",
      blocking_mode: "blocking",
    },
    {
      id: "heavy.1",
      execution_class: "cpu-bounded",
      blocking_mode: "blocking",
    },
    {
      id: "guard.b",
      execution_class: "light-parallel",
      blocking_mode: "blocking",
    },
    {
      id: "guard.c",
      execution_class: "light-parallel",
      blocking_mode: "blocking",
    },
    {
      id: "guard.d",
      execution_class: "light-parallel",
      blocking_mode: "blocking",
    },
  ];

  const serialPlan = planExecutionPhases(fixtureSuites, { maxParallel: 1 });
  if (
    serialPlan.parallelWave.length !== 0 ||
    serialPlan.serialQueue.map((s) => s.id).join(",") !==
      "guard.a,heavy.1,guard.b,guard.c,guard.d"
  ) {
    throw new Error("--serial must preserve exact selection order serially");
  }

  let active = 0;
  let peak = 0;
  const completedOrder = [];
  const run = await executePlannedSuites(fixtureSuites, {
    maxParallel: 2,
    executeSuite: async (suite, { buffered }) => {
      if (suite.execution_class === "light-parallel" && !buffered) {
        throw new Error("light-parallel wave must run buffered");
      }
      if (suite.execution_class !== "light-parallel" && buffered) {
        throw new Error("serial tail must run unbuffered");
      }
      active += 1;
      peak = Math.max(peak, active);
      await new Promise((resolve) => setTimeout(resolve, 15));
      active -= 1;
      completedOrder.push(suite.id);
      return { id: suite.id, status: "passed", exitCode: 0, elapsedMs: 15 };
    },
    classifyResult: (result, suite) =>
      classifyBlockingResult(result, suite.blocking_mode),
  });
  if (peak !== 2 || run.exitCode !== 0 || run.results.length !== 5) {
    throw new Error(
      `bounded parallel scheduler violated cap or result count: peak=${peak}, exit=${run.exitCode}, count=${run.results.length}`,
    );
  }
  if (completedOrder[completedOrder.length - 1] !== "heavy.1") {
    throw new Error(
      "serial cpu-bounded suites must run after the light-parallel wave",
    );
  }

  // Fail-fast: a blocking failure in the light-parallel wave skips the serial tail.
  let heavyRan = false;
  const abortedRun = await executePlannedSuites(fixtureSuites, {
    maxParallel: 2,
    executeSuite: async (suite) => {
      if (suite.id === "heavy.1") heavyRan = true;
      await new Promise((resolve) => setTimeout(resolve, 10));
      return {
        id: suite.id,
        status: suite.id === "guard.a" ? "failed" : "passed",
        exitCode: suite.id === "guard.a" ? 1 : 0,
        elapsedMs: 10,
      };
    },
    classifyResult: (result, suite) =>
      classifyBlockingResult(result, suite.blocking_mode),
  });
  if (heavyRan || abortedRun.exitCode !== 1) {
    throw new Error(
      "a blocking failure in the light-parallel wave must prevent the serial tail from running",
    );
  }

  // Budget exit 125 continues, and a subsequent product failure (1) overrides 125.
  const precedenceRun = await executePlannedSuites(
    [
      {
        id: "guard.slow",
        execution_class: "light-parallel",
        blocking_mode: "blocking",
      },
      {
        id: "guard.ok",
        execution_class: "light-parallel",
        blocking_mode: "blocking",
      },
      {
        id: "heavy.fail",
        execution_class: "cpu-bounded",
        blocking_mode: "blocking",
      },
    ],
    {
      maxParallel: 2,
      executeSuite: async (suite) => ({
        id: suite.id,
        status: suite.id === "guard.ok" ? "passed" : "failed",
        exitCode:
          suite.id === "guard.slow" ? 125 : suite.id === "heavy.fail" ? 1 : 0,
        elapsedMs: 5,
      }),
      classifyResult: (result, suite) =>
        classifyBlockingResult(result, suite.blocking_mode),
    },
  );
  if (precedenceRun.exitCode !== 1 || precedenceRun.results.length !== 3) {
    throw new Error(
      "strict runtime-budget exit 125 must continue and yield to subsequent product failures",
    );
  }
}

function samplePathForGlob(glob) {
  return glob
    .replaceAll("/**", "/sample/file.ts")
    .replaceAll("**/", "sample/")
    .replaceAll("**", "sample/file.ts")
    .replaceAll("*", "sample")
    .replaceAll("?", "x");
}

function verifyRoutingPrecisionContracts() {
  const selectIds = (files) =>
    new Set(selectDryRun({ files }).selected.map((suite) => suite.id));

  // D1: docs.consistency must not run on unrelated product source edits,
  // while docs, stray source READMEs, and audited config/database files must still trigger it.
  for (const file of [
    "client/libs/core/src/modules/database/view.tsx",
    "client/admin/workspaces/admin/src/modules/templates/catalog-tab.tsx",
    "client/web/workspaces/web/src/app.tsx",
    "client/libs/ui-facade/src/button.tsx",
    "server/crates/api/src/handlers/health.rs",
    "virgultum/core/src/store/doc.ts",
  ]) {
    if (selectIds([file]).has("docs.consistency")) {
      throw new Error(
        `ordinary source edit ${file} must not trigger docs.consistency`,
      );
    }
  }
  for (const file of [
    "docs/dev/README.md",
    "README.md",
    ".gitattributes",
    "client/README.md",
    "client/lib/readme.txt",
    "server/README.md",
    "virgultum/lib/README.myoxus.md",
    "server/crates/contracts/src/effective_config.rs",
    "server/crates/domain/src/database/definition/models.rs",
    "server/crates/infrastructure/migrations/1001_database_views.sql",
    "client/libs/graphql/src/graphql/database.gql",
    "client/admin/workspaces/admin/src/config.json",
  ]) {
    if (!selectIds([file]).has("docs.consistency")) {
      throw new Error(
        `documentation/README/schema contract file ${file} must trigger docs.consistency`,
      );
    }
  }

  // D2: Virgultum focused package owners must not double-run broad virgultum.vitest.
  const virgultumCoreIds = selectIds(["virgultum/core/src/store/doc.ts"]);
  for (const expected of [
    "virgultum.core.build",
    "virgultum.store.vitest",
    "virgultum.std.vitest",
    "virgultum.shared.vitest",
  ]) {
    if (!virgultumCoreIds.has(expected)) {
      throw new Error(`virgultum/core source must select ${expected}`);
    }
  }
  if (
    virgultumCoreIds.has("virgultum.vitest") ||
    virgultumCoreIds.has("virgultum.package-builds")
  ) {
    throw new Error(
      "virgultum/core source must not double-run virgultum.vitest or virgultum.package-builds",
    );
  }

  const bpmnSourceIds = selectIds([
    "virgultum/editor/blocks/bpmn/src/index.ts",
  ]);
  if (
    !bpmnSourceIds.has("bpmn.block") ||
    bpmnSourceIds.has("virgultum.vitest") ||
    bpmnSourceIds.has("virgultum.package-builds")
  ) {
    throw new Error(
      "virgultum BPMN block source must select bpmn.block without broad virgultum.vitest",
    );
  }
  if (
    !selectIds(["virgultum/core/src/services/host/types.ts"]).has("bpmn.block")
  ) {
    throw new Error(
      "virgultum/core/src/services/host/types.ts must select bpmn.block",
    );
  }
  const virgultumManifestIds = selectIds(["virgultum/core/package.json"]);
  if (
    !virgultumManifestIds.has("virgultum.package-builds") ||
    virgultumManifestIds.has("virgultum.vitest")
  ) {
    throw new Error(
      "virgultum/core/package.json must select virgultum.package-builds without virgultum.vitest",
    );
  }

  // D3: Core and Web product source edits must trigger their focused Vitest owners,
  // and locale resource edits must trigger core.i18n-quality.vitest.
  for (const [file, expectedSuite] of [
    ["client/libs/core/src/modules/database/view.tsx", "core.database.vitest"],
    [
      "client/libs/core/src/desktop/pages/workspace/inbox/model.ts",
      "core.desktop-pages.vitest",
    ],
    [
      "client/libs/core/src/desktop/dialogs/setting/index.tsx",
      "core.desktop-dialogs.vitest",
    ],
    [
      "client/libs/core/src/editor/attachment-viewer/viewer.tsx",
      "core.editor.vitest",
    ],
    [
      "client/libs/core/src/modules/template-doc/services/template-doc.ts",
      "core.template-doc.vitest",
    ],
    [
      "client/libs/core/src/components/explorer/docs-view/doc-list-item.tsx",
      "core.components.vitest",
    ],
    [
      "client/libs/core/src/modules/pdf-export/services/pdf-export.ts",
      "core.modules-docs.vitest",
    ],
    [
      "client/libs/core/src/modules/server/services/server.ts",
      "core.modules-workspace.vitest",
    ],
  ]) {
    const ids = selectIds([file]);
    if (
      !ids.has(expectedSuite) ||
      !ids.has("core.typecheck") ||
      ids.has("core.vitest")
    ) {
      throw new Error(
        `Core product source ${file} must select ${expectedSuite} and core.typecheck without broad core.vitest`,
      );
    }
  }
  const coreMobileComponentIds = selectIds([
    "client/libs/core/src/components/mobile/shell.tsx",
  ]);
  if (
    coreMobileComponentIds.has("core.components.vitest") ||
    coreMobileComponentIds.has("core.vitest")
  ) {
    throw new Error(
      "desktop-only Core Vitest gates must exclude client/libs/core/src/components/mobile/**",
    );
  }

  const webSourceIds = selectIds(["client/web/workspaces/web/src/app.tsx"]);
  if (!webSourceIds.has("web.vitest") || !webSourceIds.has("core.typecheck")) {
    throw new Error(
      "Web product source must select web.vitest and core.typecheck",
    );
  }
  const localeResourceIds = selectIds([
    "client/libs/i18n/src/resources/en.json",
  ]);
  if (
    !localeResourceIds.has("i18n.locales.vitest") ||
    !localeResourceIds.has("core.i18n-quality.vitest")
  ) {
    throw new Error(
      "locale resource edits must select both i18n.locales.vitest and core.i18n-quality.vitest",
    );
  }
  if (
    !selectIds(["client/libs/i18n/src/fr-terminology.spec.ts"]).has(
      "i18n.locales.vitest",
    )
  ) {
    throw new Error(
      "language terminology specs under client/libs/i18n/src must select i18n.locales.vitest",
    );
  }
  const timeOnlyIds = selectIds(["client/libs/i18n/src/utils/time.ts"]);
  if (
    !timeOnlyIds.has("i18n.time.vitest") ||
    timeOnlyIds.has("i18n.locales.vitest")
  ) {
    throw new Error(
      "time.ts edits must stay scoped to i18n.time.vitest without broad i18n.locales.vitest",
    );
  }
  const combinedI18nIds = selectIds([
    "client/libs/i18n/src/utils/time.ts",
    "client/libs/i18n/src/resources/fr.json",
  ]);
  if (
    !combinedI18nIds.has("i18n.locales.vitest") ||
    combinedI18nIds.has("i18n.time.vitest")
  ) {
    throw new Error(
      "i18n.locales.vitest must subsume i18n.time.vitest when both are selected",
    );
  }

  // D4: Shared frontend library edits must trigger their real consumer typechecks.
  const facadeIds = selectIds(["client/libs/ui-facade/src/button.tsx"]);
  for (const expected of [
    "ui-facade.vitest",
    "admin.typecheck",
    "core.typecheck",
  ]) {
    if (!facadeIds.has(expected)) {
      throw new Error(`UI Facade edits must select ${expected}`);
    }
  }
  const infraIds = selectIds(["client/libs/infra/src/livedata/livedata.ts"]);
  for (const expected of [
    "client.infra.vitest",
    "admin.typecheck",
    "core.typecheck",
  ]) {
    if (!infraIds.has(expected)) {
      throw new Error(`client/libs/infra source edits must select ${expected}`);
    }
  }
  const infraFixtureIds = selectIds([
    "build/fixtures/contracts/organizer-fractional-indexing.json",
  ]);
  if (
    !infraFixtureIds.has("client.infra.vitest") ||
    infraFixtureIds.has("admin.typecheck") ||
    infraFixtureIds.has("core.typecheck")
  ) {
    throw new Error(
      "organizer fixture edits must select client.infra.vitest without consumer typechecks",
    );
  }
  const routesIds = selectIds(["client/libs/routes/src/routes.ts"]);
  if (
    !routesIds.has("client.routes.vitest") ||
    !routesIds.has("admin.typecheck") ||
    routesIds.has("core.typecheck")
  ) {
    throw new Error(
      "client/libs/routes edits must select client.routes.vitest and admin.typecheck without core.typecheck",
    );
  }
  const themeIds = selectIds(["client/libs/theme/src/index.ts"]);
  for (const expected of [
    "branding.vitest",
    "admin.typecheck",
    "core.typecheck",
  ]) {
    if (!themeIds.has(expected)) {
      throw new Error(`client/libs/theme edits must select ${expected}`);
    }
  }
  const brandingAssetIds = selectIds(["client/branding/assets/logo.svg"]);
  if (
    !brandingAssetIds.has("branding.vitest") ||
    brandingAssetIds.has("admin.typecheck") ||
    brandingAssetIds.has("core.typecheck")
  ) {
    throw new Error(
      "client/branding asset edits must select branding.vitest without consumer typechecks",
    );
  }

  // D5: Prevent changed_path_selectors metadata from drifting ahead of real path_rules.
  const selectorSyncedSuites = [
    "admin.typecheck",
    "core.typecheck",
    "web.vitest",
    "core.i18n-quality.vitest",
    "core.database.vitest",
    "core.desktop-pages.vitest",
    "core.desktop-dialogs.vitest",
    "core.editor.vitest",
    "core.template-doc.vitest",
    "core.components.vitest",
    "core.modules-docs.vitest",
    "core.modules-workspace.vitest",
    "branding.vitest",
    "client.infra.vitest",
    "client.routes.vitest",
    "i18n.locales.vitest",
    "ui-facade.vitest",
    "docs.consistency",
  ];
  const suiteById = new Map(
    loadedMatrix.suites.map((suite) => [suite.id, suite]),
  );
  for (const suiteId of selectorSyncedSuites) {
    const suite = suiteById.get(suiteId);
    if (!suite) throw new Error(`missing monitored suite ${suiteId}`);
    for (const selector of suite.changed_path_selectors) {
      const sample = samplePathForGlob(selector);
      // Note: client/libs/graphql/** includes transport.ts which intentionally skips consumer typechecks.
      const probe =
        selector === "client/libs/graphql/**"
          ? "client/libs/graphql/src/operations.ts"
          : sample;
      if (!selectIds([probe]).has(suiteId)) {
        throw new Error(
          `selector drift: ${suiteId} declares changed_path_selectors "${selector}" (probed "${probe}") but no path_rule selects it`,
        );
      }
    }
  }
}

await Promise.all([
  runNode(["build/scripts/test/run.mjs", "--list", "--json"]),
  verifyCargoDiagnosticContract(),
  verifyAdminChangedPathSelection(),
  verifyDomainLayoutAndExecutionClasses(),
  verifyFastTierSelection(),
  verifyGraphqlChangedPathSelection(),
  verifyParallelSchedulerContract(),
  verifyQualityScannerSemantics(),
  verifyRoutingPrecisionContracts(),
  verifyRustChangedPathSelection(),
  verifyTimeoutProcessTree(),
  verifySuiteSubsumption(),
  verifyVitestDiagnosticContract(),
  verifyViteToolchainAndVirgultumIntegrationSelection(),
  verifyRuntimeSummaryContract(),
  verifyApiStandardRouting(),
  runNode(["build/scripts/test/verify-api-integration-domains.mjs"]),
]);
verifyClientNativeRustOwnership();
verifyRuntimeBudgetTolerance();
verifyApiQuickCompileBoundary();
verifyMatrixResultPolicy();
verifyStandardCargoProfiles();

console.log("Matrix source and process-tree self-checks passed.");
