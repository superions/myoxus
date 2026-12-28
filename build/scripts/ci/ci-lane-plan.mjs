// SPDX-License-Identifier: AGPL-3.0-or-later

const frontend = /^(?:client|virgultum)\/|^(?:package\.json|yarn\.lock)$/;
const testSource = /(?:\.(?:spec|test)\.[cm]?[jt]sx?$|^tests\/)/;
const apiIntegrationRouting =
  /^(?:server\/crates\/api\/tests\/integration\.rs|build\/test-matrix\/(?:api-integration-domains\.json|domains\/server-integration\.json)|build\/scripts\/test\/verify-api-integration-domains\.mjs)$/;
const databaseLegacyNaming =
  /^(?:server\/crates\/(?:domain|application|api|infrastructure|mcp|worker|cli)\/(?:src|migrations)\/|client\/libs\/(?:graphql\/src\/graphql|core\/src)\/|client\/(?:web\/src|admin\/workspaces\/admin\/src)\/|build\/(?:scripts|test-matrix)\/|docs\/(?:dev|ops)\/)/;

// Inspect the candidate index, including removals and both sides of moves.
// The merge lane resolves these filenames inside the trusted target helpers.
export function inventoryChecks(files, base) {
  const checks = [];
  if (
    files.some(
      (file) =>
        /^(?:client|virgultum|server\/templates)\//.test(file) ||
        file === "build/scripts/templates/generate-document-bundles.mjs",
    )
  ) {
    checks.push({
      id: "source-inventories",
      script: "check-source-inventories.mjs",
      args: ["--base", base],
    });
  }
  if (
    files.some(
      (file) =>
        file === "yarn.lock" ||
        /^client\/apps\/(?:ios|android)\/(?:package\.json|App\/(?:Podfile(?:\.lock)?|.*\.lockfile))$/.test(
          file,
        ),
    )
  ) {
    checks.push({
      id: "native-dependency-locks",
      script: "verify-native-dependency-locks.mjs",
      args: ["--check-index", base],
    });
  }
  if (
    files.some(
      (file) =>
        file === "yarn.lock" ||
        /(^|\/)package\.json$/.test(file) ||
        file === "build/scripts/ci/release-dependency-pins.json",
    )
  ) {
    checks.push({
      id: "release-dependency-pins",
      script: "verify-release-dependency-policy.mjs",
      args: ["--check-versions"],
    });
  }
  if (
    files.some(
      (file) =>
        /^server\/crates\/contracts\/inventory\/(?:graphql_contract|mcp_tools|graphql_v1_baseline|mcp_v1_baseline)\.json$/.test(
          file,
        ) ||
        file === "build/scripts/ci/verify-api-breaking-changes.mjs" ||
        file.startsWith("server/crates/api/src/graphql/") ||
        file.startsWith("server/crates/mcp/src/tool_registry"),
    )
  ) {
    checks.push({
      id: "api-breaking-changes",
      script: "verify-api-breaking-changes.mjs",
      args: [],
    });
  }
  return checks;
}

export function prChecks(files, base, deleted = []) {
  const checks = [
    {
      id: "diff",
      command: "git",
      args: ["--no-pager", "diff", "--check", base, "HEAD"],
    },
    {
      id: "workflow-lanes",
      command: "node",
      args: ["build/scripts/ci/verify-workflow-lanes.mjs"],
    },
  ];
  for (const { id, script, args } of inventoryChecks(
    [...files, ...deleted],
    base,
  )) {
    checks.push({
      id,
      command: "node",
      args: [`build/scripts/ci/${script}`, ...args],
    });
  }
  if (files.some((file) => /\.[cm]?[jt]sx?$/.test(file))) {
    checks.push({
      id: "lint.oxlint.changed",
      command: "node",
      args: ["build/scripts/ci/lint-changed-sources.mjs", base],
    });
  }
  if (files.some((file) => frontend.test(file))) {
    for (const [id, script, flag] of [
      ["no-vanilla-extract", "verify-no-vanilla-extract.mjs", "--check"],
      ["no-hardcoded-px", "verify-frontend-no-hardcoded-px.mjs", "--check"],
      [
        "ui-facade-boundary",
        "verify-ui-framework-dependency-graph.mjs",
        "--final-check",
      ],
      ["admin-ui-boundary", "verify-admin-ui-dependency-graph.mjs", "--check"],
    ])
      checks.push({
        id,
        command: "node",
        args: [`build/scripts/ci/${script}`, flag],
      });
  }
  if (files.some((file) => testSource.test(file))) {
    checks.push({
      id: "test-quality",
      command: "node",
      args: [
        "build/scripts/ci/audit-test-quality.mjs",
        "--ratchet",
        "--check-budgets",
        "--base",
        base,
      ],
    });
  }
  const allTouched = [...files, ...deleted];
  if (allTouched.some((file) => apiIntegrationRouting.test(file))) {
    checks.push({
      id: "api-integration-domains",
      command: "node",
      args: ["build/scripts/test/verify-api-integration-domains.mjs"],
    });
  }
  if (allTouched.some((file) => databaseLegacyNaming.test(file))) {
    checks.push({
      id: "database-legacy-naming",
      command: "node",
      args: ["build/scripts/ci/verify-database-legacy-naming.mjs"],
    });
  }
  return checks;
}
