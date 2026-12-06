#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Matrix-aware test runner. It intentionally keeps selection and command
// listing in one place so local runbooks and CI workflows can converge on the
// same suite IDs instead of copying shell snippets.

import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import process from "node:process";

import { loadTestMatrix } from "./matrix-loader.mjs";
import {
  invalidApiTarget,
  selectSuites as selectMatrixSuites,
  validateMatrix as validateLoadedMatrix,
} from "./matrix-engine.mjs";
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

const repoRoot = path.resolve(import.meta.dirname, "../../..");
const runOutputRoot = path.join(repoRoot, "output/test-runs");
const DEFAULT_MAX_PARALLEL = 4;
const MAX_ALLOWED_PARALLEL = 8;

function parseMaxParallel(rawValue, sourceLabel) {
  const parsed = Number(rawValue);
  if (
    !Number.isInteger(parsed) ||
    parsed < 1 ||
    parsed > MAX_ALLOWED_PARALLEL
  ) {
    throw new Error(
      `${sourceLabel} must be an integer between 1 and ${MAX_ALLOWED_PARALLEL}, got "${rawValue}"`,
    );
  }
  return parsed;
}

const argv = process.argv.slice(2);
const options = {
  suites: [],
  tiers: [],
  onlyTiers: [],
  files: [],
  changed: false,
  list: false,
  dryRun: false,
  json: false,
  strict: false,
  allowNightly: false,
  includeManual: false,
  maxParallel: process.env.MYOXUS_MATRIX_MAX_PARALLEL
    ? parseMaxParallel(
        process.env.MYOXUS_MATRIX_MAX_PARALLEL,
        "MYOXUS_MATRIX_MAX_PARALLEL",
      )
    : DEFAULT_MAX_PARALLEL,
  base: "origin/wip",
  extraArgs: [],
};

function takeValue(args, index, flag) {
  const current = args[index];
  if (current.includes("="))
    return [current.slice(current.indexOf("=") + 1), index];
  if (index + 1 >= args.length) throw new Error(`${flag} expects a value`);
  return [args[index + 1], index + 1];
}

for (let index = 0; index < argv.length; index += 1) {
  const arg = argv[index];
  if (arg === "--") {
    options.extraArgs = argv.slice(index + 1);
    break;
  }
  if (arg === "--changed") {
    options.changed = true;
  } else if (arg === "--list") {
    options.list = true;
  } else if (arg === "--dry-run") {
    options.dryRun = true;
  } else if (arg === "--json") {
    options.json = true;
  } else if (arg === "--strict") {
    options.strict = true;
  } else if (arg === "--allow-nightly") {
    options.allowNightly = true;
  } else if (arg === "--include-manual") {
    options.includeManual = true;
  } else if (arg === "--serial") {
    options.maxParallel = 1;
  } else if (arg === "--max-parallel" || arg.startsWith("--max-parallel=")) {
    const [value, next] = takeValue(argv, index, "--max-parallel");
    options.maxParallel = parseMaxParallel(value, "--max-parallel");
    index = next;
  } else if (arg === "--suite" || arg.startsWith("--suite=")) {
    const [value, next] = takeValue(argv, index, "--suite");
    options.suites.push(
      ...value
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean),
    );
    index = next;
  } else if (arg === "--tier" || arg.startsWith("--tier=")) {
    const [value, next] = takeValue(argv, index, "--tier");
    options.tiers.push(
      ...value
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean),
    );
    index = next;
  } else if (arg === "--only-tier" || arg.startsWith("--only-tier=")) {
    const [value, next] = takeValue(argv, index, "--only-tier");
    options.onlyTiers.push(
      ...value
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean),
    );
    index = next;
  } else if (arg === "--files" || arg.startsWith("--files=")) {
    const [value, next] = takeValue(argv, index, "--files");
    options.files.push(
      ...value
        .split(",")
        .map((item) => item.trim())
        .filter(Boolean),
    );
    index = next;
  } else if (arg === "--base" || arg.startsWith("--base=")) {
    const [value, next] = takeValue(argv, index, "--base");
    options.base = value;
    index = next;
  } else {
    throw new Error(`Unknown option: ${arg}`);
  }
}

const matrix = loadTestMatrix(repoRoot);
const { suites, runtimeBudgets } = matrix;
const runtimeBudgetBySuite = new Map(
  (runtimeBudgets.budgets ?? []).map((budget) => [budget.suite_id, budget]),
);
const runtimeBudgetTolerancePercent = Number(
  runtimeBudgets.policy?.fluctuation_tolerance_percent,
);

function gitOutput(args) {
  try {
    return execFileSync("git", args, {
      cwd: repoRoot,
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
      stdio: ["ignore", "pipe", "ignore"],
    })
      .split("\n")
      .filter(Boolean);
  } catch {
    return [];
  }
}

function changedFiles() {
  if (options.files.length > 0) return [...new Set(options.files)];
  return [
    ...gitOutput(["diff", "--name-only", "--cached"]),
    ...gitOutput(["diff", "--name-only"]),
    ...gitOutput(["diff", "--name-only", `${options.base}...HEAD`]),
    ...gitOutput(["ls-files", "--others", "--exclude-standard"]),
  ]
    .filter(Boolean)
    .filter((file, index, all) => all.indexOf(file) === index);
}

function requiresStrict(suite) {
  return suite.tier === "release-strict" && !options.strict;
}

function requiresNightly(suite) {
  return suite.tier === "nightly" && !options.allowNightly;
}

function requiresManualOptIn(suite, reasonItems) {
  // Explicit suite selection is already a manual action. Changed-path and tier
  // selection may surface manual browser/device suites for visibility, but they
  // must not spend local/CI time unless the caller opted into that cost.
  if (reasonItems.some((reason) => reason.type === "explicit")) return false;
  if (suite.blocking_mode === "manual-only") return !options.includeManual;
  if (suite.blocking_mode === "manual-or-strict") {
    return !options.includeManual && !options.strict;
  }
  return false;
}

function selectSuites() {
  return selectMatrixSuites(matrix, {
    suites: options.suites,
    tiers: options.tiers,
    onlyTiers: options.onlyTiers,
    files: options.files,
    changed: options.changed,
    includeManual: options.includeManual,
    resolveChangedFiles: changedFiles,
  });
}

function suiteSummary(suite, reasonItems) {
  const runtimeBudget = runtimeBudgetBySuite.get(suite.id) ?? null;
  return {
    id: suite.id,
    tier: suite.tier,
    owner_domain: suite.owner_domain,
    blocking_mode: suite.blocking_mode,
    default_gate: suite.default_gate,
    cwd: suite.cwd,
    command: suite.command,
    required_services: suite.required_services,
    expected_artifacts: suite.expected_artifacts,
    timeout_seconds: suite.timeout_seconds,
    subsumes_suites: suite.subsumes_suites ?? [],
    execution_class: suite.execution_class,
    parallelism_rule: suite.parallelism_rule,
    cleanup_isolation_rule: suite.cleanup_isolation_rule,
    runtime_budget: runtimeBudget,
    manual_opt_in_required: requiresManualOptIn(suite, reasonItems),
    reasons: reasonItems,
  };
}

function isSuiteRunnable(suite, reasonItems) {
  return (
    suite.tier !== "retired" &&
    !requiresStrict(suite) &&
    !requiresNightly(suite) &&
    !requiresManualOptIn(suite, reasonItems)
  );
}

function printHumanSelection(selected, reasons, changed, executionPlan) {
  if (changed) {
    console.log(`Changed files considered: ${changed.length}`);
    for (const file of changed.slice(0, 40)) console.log(`  - ${file}`);
    if (changed.length > 40) console.log(`  ... ${changed.length - 40} more`);
    console.log("");
  }
  if (selected.length === 0) {
    console.log("No suites selected.");
    return;
  }
  console.log("Selected suites:");
  for (const suite of selected) {
    console.log(`- ${suite.id} [${suite.tier}/${suite.owner_domain}]`);
    console.log(`  cwd: ${suite.cwd}`);
    console.log(`  command: ${suite.command || "(retired)"}`);
    console.log(`  execution: ${suite.execution_class}`);
    console.log(
      `  services: ${(suite.required_services ?? []).join(", ") || "none"}`,
    );
    console.log(`  timeout: ${suite.timeout_seconds}s`);
    const runtimeBudget = runtimeBudgetBySuite.get(suite.id);
    if (runtimeBudget) {
      const warnCeiling =
        Number(runtimeBudget.warn_budget_ms) *
        (1 + runtimeBudgetTolerancePercent / 100);
      const strictCeiling =
        Number(runtimeBudget.strict_budget_ms) *
        (1 + runtimeBudgetTolerancePercent / 100);
      console.log(
        `  runtime budget: warn ${runtimeBudget.warn_budget_ms}ms, strict ${runtimeBudget.strict_budget_ms}ms; ` +
          `${runtimeBudgetTolerancePercent}% fluctuation ceilings ${warnCeiling}ms/${strictCeiling}ms`,
      );
    }
    console.log(
      `  artifacts: ${(suite.expected_artifacts ?? []).join(", ") || "none"}`,
    );
    for (const reason of reasons.get(suite.id) ?? []) {
      if (reason.type === "changed") {
        for (const rule of reason.rules) {
          console.log(
            `  reason: ${rule.rule} - ${rule.reason} (${rule.fileCount} file(s))`,
          );
        }
      } else {
        console.log(`  reason: ${reason.reason}`);
      }
    }
    if (requiresManualOptIn(suite, reasons.get(suite.id) ?? [])) {
      console.log(
        "  manual-only: will be skipped unless selected with --suite or --include-manual",
      );
    }
  }
  if (executionPlan.parallelWave.length >= 2) {
    console.log("");
    console.log(
      `Execution plan: ${executionPlan.parallelWave.length} light-parallel suite(s) concurrently ` +
        `(max ${executionPlan.effectiveMaxParallel}), followed by ${executionPlan.serialQueue.length} serial suite(s).`,
    );
  }
}

async function runSuite(suite, reasonItems, { buffered = false } = {}) {
  if (suite.tier === "retired") {
    return {
      id: suite.id,
      status: "retired",
      elapsedMs: 0,
      exitCode: 0,
      skipped: true,
    };
  }
  if (requiresStrict(suite)) {
    return {
      id: suite.id,
      status: "skipped",
      elapsedMs: 0,
      exitCode: 0,
      skipped: true,
      reason: "release-strict suite requires --strict",
    };
  }
  if (requiresNightly(suite)) {
    return {
      id: suite.id,
      status: "skipped",
      elapsedMs: 0,
      exitCode: 0,
      skipped: true,
      reason: "nightly suite requires --allow-nightly",
    };
  }
  if (requiresManualOptIn(suite, reasonItems)) {
    return {
      id: suite.id,
      status: "skipped",
      elapsedMs: 0,
      exitCode: 0,
      skipped: true,
      reason: "manual-only suite requires explicit --suite or --include-manual",
    };
  }
  if (invalidApiTarget(suite.command)) {
    return {
      id: suite.id,
      status: "blocked",
      elapsedMs: 0,
      exitCode: 2,
      error:
        "Refusing an unowned myoxus-api integration target. Use `integration`, `integration_quick` or `sync_load_protocol`.",
    };
  }
  const suiteCwd = path.resolve(repoRoot, suite.cwd);
  // CLI arguments are literal values, never extra suite shell programs.
  const command =
    options.extraArgs.length > 0
      ? `${suite.command} ${options.extraArgs.map((arg) => `'${arg.replaceAll("'", "'\"'\"'")}'`).join(" ")}`
      : suite.command;
  const suiteEnv = {
    ...process.env,
    // Matrix Cargo shapes intentionally trade incremental state for bounded,
    // repeatable host pressure. Standard gates never emit debug information,
    // so adjacent Rust suites can reuse one cache-compatible artifact shape.
    // Explicit native-crash diagnostics run outside the matrix and may opt in.
    CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL ?? "0",
    CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS ?? "8",
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_PROFILE_TEST_DEBUG: "0",
    MYOXUS_MATRIX_SUITE_ID: suite.id,
  };
  const result = await runWithProcessTreeTimeout(
    "bash",
    [
      path.join(repoRoot, "build/scripts/test/scope-guard.sh"),
      "bash",
      // Keep the caller's selected toolchain. A second login shell can reset
      // PATH to Apple's Python after a Homebrew preflight already succeeded.
      "-c",
      command,
    ],
    {
      cwd: suiteCwd,
      stdio: "inherit",
      captureOutput: buffered,
      timeoutMs: Number(suite.timeout_seconds) * 1000,
      env: suiteEnv,
    },
  );
  const elapsedMs = result.elapsedMs;
  const timedOut = result.timedOut;
  const runtimeBudget = runtimeBudgetBySuite.get(suite.id) ?? null;
  const budget = evaluateRuntimeBudget(
    elapsedMs,
    runtimeBudget,
    runtimeBudgetTolerancePercent,
  );
  const budgetFailure =
    options.strict && budget?.strictExceeded === true && !timedOut;
  const exitCode = suiteExitCode(result, budgetFailure);
  const budgetWarning =
    budget && budget.status !== "within"
      ? `runtime budget ${budget.status} for ${suite.id}: ${elapsedMs}ms ` +
        `(declared warn ${budget.warnBudgetMs}ms, strict ${budget.strictBudgetMs}ms; ` +
        `${budget.fluctuationTolerancePercent}% ceilings ${budget.warnToleranceCeilingMs}ms/${budget.strictToleranceCeilingMs}ms); ` +
        (budgetFailure
          ? "failing strict run"
          : budget.toleratedFluctuation
            ? "tolerating configured fluctuation"
            : "recording warning")
      : null;
  if (budgetWarning && !buffered) {
    console.warn(budgetWarning);
  }
  return {
    id: suite.id,
    status: exitCode === 0 ? "passed" : "failed",
    elapsedMs,
    exitCode,
    timedOut,
    budget,
    signal: result.signal,
    error: timedOut
      ? `suite exceeded ${suite.timeout_seconds}s; complete process group terminated`
      : result.error?.message,
    ...(buffered
      ? {
          _bufferedStdout: result.stdout ?? "",
          _bufferedStderr: result.stderr ?? "",
          _budgetWarning: budgetWarning,
        }
      : {}),
  };
}

function writeRunArtifact(payload) {
  mkdirSync(runOutputRoot, { recursive: true });
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const file = path.join(runOutputRoot, `matrix-run-${stamp}.json`);
  writeFileSync(file, `${JSON.stringify(payload, null, 2)}\n`);
  return path.relative(repoRoot, file);
}

validateLoadedMatrix(matrix);

if (options.list) {
  const list = suites.map((suite) => ({
    id: suite.id,
    tier: suite.tier,
    owner_domain: suite.owner_domain,
    execution_class: suite.execution_class,
    blocking_mode: suite.blocking_mode,
    default_gate: suite.default_gate,
    command: suite.command,
  }));
  if (options.json) console.log(JSON.stringify({ suites: list }, null, 2));
  else {
    for (const suite of list) {
      console.log(
        `${suite.id.padEnd(34)} ${suite.tier.padEnd(15)} ${suite.owner_domain.padEnd(20)} ${suite.execution_class.padEnd(15)} ${suite.blocking_mode}`,
      );
    }
  }
  process.exit(0);
}

const { selected, reasons, changedFiles: changed } = selectSuites();
const executionPlan = planExecutionPhases(selected, {
  maxParallel: options.maxParallel,
  hasExtraArgs: options.extraArgs.length > 0,
  isRunnable: (suite) => isSuiteRunnable(suite, reasons.get(suite.id) ?? []),
});
const payload = {
  generatedAt: new Date().toISOString(),
  dryRun: options.dryRun,
  runtimeBudgetPolicy: runtimeBudgets.policy,
  executionPlan: {
    maxParallel: executionPlan.effectiveMaxParallel,
    parallelWave: executionPlan.parallelWave.map((suite) => suite.id),
    serialQueue: executionPlan.serialQueue.map((suite) => suite.id),
  },
  changedFiles: changed,
  selected: selected.map((suite) =>
    suiteSummary(suite, reasons.get(suite.id) ?? []),
  ),
};

if (options.dryRun) {
  // A large selection must drain its pipe before exit; otherwise Node can
  // truncate machine-readable plans at the pipe buffer boundary.
  if (options.json)
    await new Promise((resolve) =>
      process.stdout.write(`${JSON.stringify(payload, null, 2)}\n`, resolve),
    );
  else printHumanSelection(selected, reasons, changed, executionPlan);
  process.exit(0);
}

printHumanSelection(selected, reasons, changed, executionPlan);
const runStartedAt = process.hrtime.bigint();
if (executionPlan.parallelWave.length >= 2) {
  console.log("");
  console.log(
    `==> Starting ${executionPlan.parallelWave.length} light-parallel suite(s) (max ${executionPlan.effectiveMaxParallel} concurrent)`,
  );
}

const { results: rawResults, exitCode } = await executePlannedSuites(selected, {
  maxParallel: options.maxParallel,
  hasExtraArgs: options.extraArgs.length > 0,
  isRunnable: (suite) => isSuiteRunnable(suite, reasons.get(suite.id) ?? []),
  executeSuite: (suite, { buffered }) =>
    runSuite(suite, reasons.get(suite.id) ?? [], { buffered }),
  classifyResult: (result, suite) =>
    classifyBlockingResult(result, suite.blocking_mode),
  onSuiteStart: (suite, { buffered }) => {
    if (!buffered) {
      console.log("");
      console.log(`==> ${suite.id}`);
    }
  },
  onSuiteComplete: (suite, result, { buffered }) => {
    if (!buffered) return;
    console.log("");
    console.log(
      `==> ${suite.id} [light-parallel, ${result.status}, ${result.elapsedMs}ms]`,
    );
    if (result._bufferedStdout) {
      process.stdout.write(result._bufferedStdout);
      if (!result._bufferedStdout.endsWith("\n")) process.stdout.write("\n");
    }
    if (result._bufferedStderr) {
      process.stderr.write(result._bufferedStderr);
      if (!result._bufferedStderr.endsWith("\n")) process.stderr.write("\n");
    }
    if (result._budgetWarning) {
      console.warn(result._budgetWarning);
    }
  },
});

const totalElapsedMs = Number(
  (process.hrtime.bigint() - runStartedAt) / 1_000_000n,
);
const results = rawResults.map(
  ({ _bufferedStdout, _bufferedStderr, _budgetWarning, ...clean }) => clean,
);

const runPayload = {
  ...payload,
  totalElapsedMs,
  results,
};
const artifact = writeRunArtifact(runPayload);
console.log("");
console.log(`Matrix timing/result artifact: ${artifact}`);
if (options.json) console.log(JSON.stringify(runPayload, null, 2));
process.exit(exitCode);
