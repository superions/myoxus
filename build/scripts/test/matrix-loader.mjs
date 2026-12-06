// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Canonical loader for the domain-modular Myoxus test matrix. Reads
// build/test-matrix/domains/*.json in deterministic owners.json order and
// exposes one validated view for runners, self-checks and CI guards.

import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";

export const ALLOWED_TIERS = new Set([
  "precommit",
  "fast",
  "contract",
  "integration",
  "compatibility",
  "container-contract",
  "browser-smoke",
  "browser-flow",
  "browser-visual",
  "browser-manual",
  "quarantine",
  "nightly",
  "release-strict",
  "release-manual",
  "retired",
]);

export const ALLOWED_EXECUTION_CLASSES = new Set([
  "light-parallel",
  "cpu-bounded",
  "service-serial",
  "browser-serial",
  "exclusive",
  "not-runnable",
]);

function readJson(filePath) {
  return JSON.parse(readFileSync(filePath, "utf8"));
}

export function loadTestMatrix(repoRoot) {
  const matrixRoot = path.join(repoRoot, "build/test-matrix");
  const domainsRoot = path.join(matrixRoot, "domains");
  const owners = readJson(path.join(matrixRoot, "owners.json"));
  const runtimeBudgets = readJson(
    path.join(matrixRoot, "runtime-budgets.json"),
  );
  const testQualityBudgets = readJson(
    path.join(matrixRoot, "test-quality-budgets.json"),
  );

  const ownerNames = Object.keys(owners);
  const ownerOrder = new Map(ownerNames.map((name, index) => [name, index]));
  const domainFileNames = readdirSync(domainsRoot)
    .filter((entry) => entry.endsWith(".json"))
    .sort((left, right) => {
      const leftDomain = left.slice(0, -".json".length);
      const rightDomain = right.slice(0, -".json".length);
      const leftIndex = ownerOrder.get(leftDomain) ?? Number.MAX_SAFE_INTEGER;
      const rightIndex = ownerOrder.get(rightDomain) ?? Number.MAX_SAFE_INTEGER;
      if (leftIndex !== rightIndex) return leftIndex - rightIndex;
      return left.localeCompare(right);
    });

  const suites = [];
  const pathRules = [];
  const domainManifests = [];
  const seenDomains = new Set();
  const loadErrors = [];

  for (const fileName of domainFileNames) {
    const filePath = path.join(domainsRoot, fileName);
    const relativePath = path
      .relative(repoRoot, filePath)
      .replaceAll("\\", "/");
    const expectedDomain = fileName.slice(0, -".json".length);
    const manifest = readJson(filePath);

    if (manifest.schema_version !== 1) {
      loadErrors.push(`${relativePath}: unsupported schema_version`);
    }
    if (manifest.domain !== expectedDomain) {
      loadErrors.push(
        `${relativePath}: domain "${manifest.domain}" must match filename "${expectedDomain}"`,
      );
    }
    if (!owners[expectedDomain]) {
      loadErrors.push(
        `${relativePath}: domain "${expectedDomain}" is not declared in owners.json`,
      );
    }
    if (!Array.isArray(manifest.suites)) {
      loadErrors.push(`${relativePath}: suites must be an array`);
    }
    if (!Array.isArray(manifest.path_rules)) {
      loadErrors.push(`${relativePath}: path_rules must be an array`);
    }

    seenDomains.add(expectedDomain);
    domainManifests.push({
      domain: expectedDomain,
      filePath,
      relativePath,
      manifest,
    });

    for (const suite of manifest.suites ?? []) {
      if (suite.owner_domain !== expectedDomain) {
        loadErrors.push(
          `${relativePath}: suite "${suite.id}" has owner_domain "${suite.owner_domain}" instead of "${expectedDomain}"`,
        );
      }
      suites.push(suite);
    }

    for (const rule of manifest.path_rules ?? []) {
      pathRules.push(rule);
    }
  }

  for (const ownerDomain of ownerNames) {
    if (!seenDomains.has(ownerDomain)) {
      loadErrors.push(
        `build/test-matrix/domains/${ownerDomain}.json is missing for owner domain "${ownerDomain}"`,
      );
    }
  }

  if (loadErrors.length > 0) {
    throw new Error(
      `Invalid test matrix domain layout:\n${loadErrors.map((error) => `- ${error}`).join("\n")}`,
    );
  }

  return {
    matrixRoot,
    domainsRoot,
    owners,
    suites,
    pathRules,
    runtimeBudgets,
    testQualityBudgets,
    domainManifests,
  };
}
