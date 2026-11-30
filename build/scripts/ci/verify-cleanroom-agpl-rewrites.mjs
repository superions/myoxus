#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Deterministic provenance verifier for AGPL rewrites across client/ and
 * virgultum/.
 *
 * Enforces provenance integrity ONLY — never text similarity, line overlap,
 * n-gram token-shape heuristics, or line-count caps:
 *   Rule 1: No contradictory top-of-file SPDX-License-Identifier headers vs.
 *           effective client/REUSE.toml or virgultum/provenance/sources.json.
 *   Rule 2: No in-place MIT -> AGPL header swaps at paths classified F1/F2
 *           at the pinned wave baseline commit (except syntactically pure AGPL
 *           index.ts(x) barrels targeting verified M0/C0 modules or packages).
 *   Diagnostics: Actionable per-violation provenance metadata (path, rule,
 *                baseline origin, and manifest vs. header licenses).
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import {
  basename,
  dirname,
  extname,
  join,
  posix,
  relative,
  resolve,
} from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const DEFAULT_REPO_ROOT = resolve(SCRIPT_DIR, "../../..");
export const DEFAULT_BASELINE_COMMIT = "ecee1effc";
export const WAVE2_BASELINE_COMMIT = "4b78e32f7";

const CLIENT_REUSE_PATH = "client/REUSE.toml";
const VIRGULTUM_SOURCES_PATH = "virgultum/provenance/sources.json";
const SKIPPED_DIRS = new Set([".git", ".yarn", "node_modules"]);
const CODE_EXTENSIONS = new Set([
  ".ts",
  ".tsx",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
  ".css",
]);

export const CLIENT_MONITORED_SUBTREES = [
  "client/libs/core/src/editor/ai/",
  "client/libs/core/src/desktop/dialogs/",
  "client/libs/core/src/desktop/pages/",
  "client/libs/core/src/components/structure-tree/",
  "client/libs/core/src/components/page-list/",
  "client/libs/core/src/components/explorer/",
  "client/libs/core/src/components/workspace-property-types/",
  "client/libs/core/src/components/comment/",
];

export const CLIENT_WAVE2_MONITORED_SUBTREES = [
  "client/libs/core/src/components/tags/",
  "client/libs/core/src/components/properties/",
  "client/libs/core/src/components/filter/",
  "client/libs/core/src/components/system-property-types/",
  "client/libs/core/src/components/member-selector/",
  "client/libs/core/src/components/notification/",
  "client/libs/core/src/components/myoxus/empty/",
  "client/libs/core/src/components/cloud/",
  "client/libs/core/src/components/root-app-sidebar/",
  "client/libs/core/src/components/workspace-selector/",
  "client/libs/core/src/components/document-header-menu/",
  "client/libs/core/src/modules/notification/",
  "client/libs/core/src/modules/share-menu/",
  "client/libs/core/src/modules/app-sidebar/",
  "client/libs/core/src/modules/quicksearch/",
  "client/libs/core/src/modules/peek-view/",
  "client/libs/core/src/editor/attachment-viewer/",
  "client/libs/core/src/editor/view-extensions/editor-config/toolbar/",
  "client/libs/core/src/editor/view-extensions/edgeless-block-header/",
];

export const VIRGULTUM_MONITORED_SUBTREES = [
  "virgultum/editor/all/src/fragments/outline/",
  "virgultum/editor/all/src/fragments/frame-panel/",
  "virgultum/editor/all/src/widgets/linked-doc/",
  "virgultum/editor/all/src/widgets/slash-menu/",
  "virgultum/editor/all/src/widgets/drag-handle/",
  "virgultum/integration-test/src/",
];

export const VIRGULTUM_WAVE2_MONITORED_SUBTREES = [
  "virgultum/editor/all/src/widgets/toolbar/",
  "virgultum/core/src/services/toolbar-service/",
  "virgultum/editor/all/src/blocks/root/configs/",
  "virgultum/editor/all/src/blocks/root/edgeless/configs/toolbar/",
];

function git(repoRoot, args, options = {}) {
  return execFileSync("git", args, {
    cwd: repoRoot,
    encoding: options.encoding ?? "utf8",
    maxBuffer: 64 * 1024 * 1024,
    stdio: ["pipe", "pipe", "pipe"],
    ...options,
  });
}

function hasGitBaseline(repoRoot, baseline) {
  try {
    git(repoRoot, ["cat-file", "-e", `${baseline}^{commit}`]);
    return true;
  } catch {
    return false;
  }
}

function walkFiles(repoRoot, relativeRoot) {
  const results = [];
  const start = join(repoRoot, relativeRoot);
  if (!existsSync(start)) return results;
  const stack = [start];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of readdirSync(current, { withFileTypes: true })) {
      if (entry.isDirectory() && SKIPPED_DIRS.has(entry.name)) continue;
      const full = join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(full);
      } else if (entry.isFile()) {
        results.push(relative(repoRoot, full).replaceAll("\\", "/"));
      }
    }
  }
  return results.sort();
}

function listCurrentFiles(repoRoot, roots) {
  if (existsSync(join(repoRoot, ".git"))) {
    try {
      return git(repoRoot, ["ls-files", "-z", "--", ...roots])
        .split("\0")
        .filter(Boolean)
        .filter((file) => existsSync(join(repoRoot, file)))
        .sort();
    } catch {
      // Fallback for non-Git extracted archives.
    }
  }
  return [
    ...new Set(roots.flatMap((root) => walkFiles(repoRoot, root))),
  ].sort();
}

function parseTomlArray(inner) {
  const values = [];
  let current = "";
  let quoted = false;
  let escaped = false;
  for (const ch of inner) {
    if (escaped) {
      current += ch;
      escaped = false;
      continue;
    }
    if (ch === "\\" && quoted) {
      current += ch;
      escaped = true;
      continue;
    }
    if (ch === '"') {
      current += ch;
      quoted = !quoted;
      continue;
    }
    if (ch === "," && !quoted) {
      if (current.trim()) values.push(JSON.parse(current.trim()));
      current = "";
      continue;
    }
    current += ch;
  }
  if (current.trim()) values.push(JSON.parse(current.trim()));
  return values;
}

export function parseReuseTomlText(content) {
  const annotations = [];
  let annotation = null;
  let arrayKey = null;
  for (const raw of content.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    if (line === "[[annotations]]") {
      if (annotation) annotations.push(annotation);
      annotation = {};
      arrayKey = null;
      continue;
    }
    if (!annotation) continue;
    if (arrayKey) {
      if (line === "]") {
        arrayKey = null;
      } else {
        annotation[arrayKey].push(JSON.parse(line.replace(/,\s*$/, "")));
      }
      continue;
    }
    const match = line.match(/^([A-Za-z0-9_-]+)\s*=\s*(.*)$/);
    if (!match) continue;
    const [, key, rawValue] = match;
    if (rawValue === "[") {
      annotation[key] = [];
      arrayKey = key;
    } else if (rawValue.startsWith("[") && rawValue.endsWith("]")) {
      annotation[key] = parseTomlArray(rawValue.slice(1, -1));
    } else if (rawValue.startsWith('"')) {
      annotation[key] = JSON.parse(rawValue);
    } else if (rawValue === "true" || rawValue === "false") {
      annotation[key] = rawValue === "true";
    } else {
      annotation[key] = rawValue;
    }
  }
  if (annotation) annotations.push(annotation);
  return annotations;
}

function globToRegex(pattern) {
  const escaped = pattern
    .replace(/[.+^${}()|[\]\\]/g, "\\$&")
    .replace(/\*\*/g, "::DOUBLESTAR::")
    .replace(/\*/g, "[^/]*")
    .replace(/::DOUBLESTAR::/g, ".*");
  return new RegExp(`^${escaped}/?$`);
}

function normalizeStrings(value) {
  if (typeof value === "string") return [value];
  return Array.isArray(value)
    ? value.filter((entry) => typeof entry === "string")
    : [];
}

function buildClientMatcher(annotations) {
  const exactMap = new Map();
  const globRules = [];
  for (const annotation of annotations) {
    const rawPaths = annotation.path;
    const patterns =
      typeof rawPaths === "string"
        ? [rawPaths]
        : Array.isArray(rawPaths)
          ? rawPaths
          : [];
    const entry = {
      origin: annotation["X-Myoxus-Origin"] ?? null,
      licenses: normalizeStrings(annotation["SPDX-License-Identifier"]),
      precedence: annotation.precedence ?? "closest",
    };
    for (const pattern of patterns) {
      if (pattern.includes("*")) {
        globRules.push({ regex: globToRegex(pattern), entry });
      } else {
        const list = exactMap.get(pattern) ?? [];
        list.push(entry);
        exactMap.set(pattern, list);
      }
    }
  }

  return function resolveClientEntry(repoRelativePath) {
    const clientRel = repoRelativePath.startsWith("client/")
      ? repoRelativePath.slice("client/".length)
      : repoRelativePath;
    const matches = [];
    const exact = exactMap.get(clientRel);
    if (exact) matches.push(...exact);
    for (const rule of globRules) {
      if (rule.regex.test(clientRel)) matches.push(rule.entry);
    }
    if (matches.length === 0) return null;
    // Last matching REUSE annotation takes precedence if multiple match,
    // matching REUSE specification; in Myoxus exact single-match is enforced.
    const chosen = matches[matches.length - 1];
    return {
      origin: chosen.origin,
      licenses: chosen.licenses,
      licenseExpression: chosen.licenses.join(" AND "),
    };
  };
}

function buildVirgultumMap(sourcesJson) {
  const map = new Map();
  for (const annotation of sourcesJson.annotations ?? []) {
    const origin = annotation.origin ?? null;
    const licenseExpression = annotation.licenseExpression ?? "";
    const licenses = licenseExpression ? [licenseExpression] : [];
    for (const file of annotation.files ?? []) {
      map.set(file.path, { origin, licenses, licenseExpression });
    }
  }
  return map;
}

/**
 * Parse SPDX-License-Identifier tags exclusively from the top-of-file comment
 * block, cleanly stripping trailing block-comment terminators (`*\/`, `-->`).
 */
export function parseTopOfFileSpdxLicenses(bytes) {
  if (bytes.includes(0)) return [];
  const licenses = new Set();
  let closing = null;
  for (const line of bytes
    .toString("utf8")
    .replace(/^\uFEFF/, "")
    .split(/\r?\n/)) {
    const text = line.trim();
    if (!text || text.startsWith("#!") || text.startsWith("<?xml")) continue;
    if (!closing) {
      if (text.startsWith("/*")) closing = "*/";
      else if (text.startsWith("<!--")) closing = "-->";
      else if (!text.startsWith("//") && !text.startsWith("#")) break;
    }
    const match = text.match(
      /SPDX-License-Identifier:\s*(.+?)(?:\s*\*\/|\s*-->)?$/,
    );
    if (match) licenses.add(match[1].trim());
    if (closing && text.includes(closing)) closing = null;
  }
  return [...licenses];
}

function isAgplOrigin(entry) {
  return (
    entry != null &&
    (entry.origin === "M0" || entry.origin === "C0") &&
    entry.licenseExpression === "AGPL-3.0-or-later"
  );
}

function isMitOrigin(entry) {
  return (
    entry != null &&
    (entry.origin === "F1" || entry.origin === "F2") &&
    entry.licenseExpression === "MIT"
  );
}

/**
 * Strip JS/TS/CSS comments (`// ...`, `/* ... *\/`) while preserving string
 * and template literal contents so embedded `https://` is untouched.
 */
export function stripCommentsPreserveStrings(source) {
  let out = "";
  let i = 0;
  const len = source.length;
  let quote = null;
  while (i < len) {
    const ch = source[i];
    const next = i + 1 < len ? source[i + 1] : "";
    if (quote) {
      out += ch;
      if (ch === "\\" && i + 1 < len) {
        out += source[i + 1];
        i += 2;
        continue;
      }
      if (ch === quote) quote = null;
      i += 1;
      continue;
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      quote = ch;
      out += ch;
      i += 1;
      continue;
    }
    if (ch === "/" && next === "/") {
      i += 2;
      while (i < len && source[i] !== "\n") i += 1;
      continue;
    }
    if (ch === "/" && next === "*") {
      i += 2;
      while (i < len && !(source[i] === "*" && source[i + 1] === "/")) {
        if (source[i] === "\n") out += "\n";
        i += 1;
      }
      i += 2;
      continue;
    }
    out += ch;
    i += 1;
  }
  return out;
}

function resolveRelativeTarget(repoRoot, fromFile, specifier) {
  const baseDir = posix.dirname(fromFile);
  const raw = posix.normalize(posix.join(baseDir, specifier));
  const candidates = [];
  if (/\.(?:js|jsx|mjs|cjs)$/.test(raw)) {
    const stem = raw.replace(/\.(?:js|jsx|mjs|cjs)$/, "");
    candidates.push(
      `${stem}.ts`,
      `${stem}.tsx`,
      `${stem}.mts`,
      `${stem}.js`,
      `${stem}.jsx`,
      `${stem}.mjs`,
    );
  } else if (/\.(?:ts|tsx|mts)$/.test(raw)) {
    candidates.push(raw);
  } else {
    candidates.push(
      `${raw}.ts`,
      `${raw}.tsx`,
      `${raw}.mts`,
      `${raw}.js`,
      `${raw}.jsx`,
      `${raw}/index.ts`,
      `${raw}/index.tsx`,
      `${raw}/index.js`,
      `${raw}/index.jsx`,
    );
  }
  for (const candidate of candidates) {
    if (existsSync(join(repoRoot, candidate))) return candidate;
  }
  return null;
}

/**
 * Determine whether `filePath` is a syntactically pure barrel `index.ts(x)`
 * whose only statements are `export ... from` re-exports and whose local
 * relative targets are all verified M0/C0 AGPL-3.0-or-later modules.
 */
export function isPureAgplBarrel(
  repoRoot,
  filePath,
  sourceText,
  resolveOrigin,
) {
  const name = basename(filePath);
  if (name !== "index.ts" && name !== "index.tsx") return false;
  const stripped = stripCommentsPreserveStrings(sourceText).trim();
  if (!stripped) return false;

  // Match strictly one or more `export ... from "...";` statements with zero
  // intervening local declarations, types, imports, or expressions.
  const exportStmtRe =
    /\s*export\s+(?:type\s+)?(?:\*(?:\s+as\s+[A-Za-z_$][A-Za-z0-9_$]*)?|\{[\s\S]*?\})\s+from\s+["']([^"']+)["']\s*;?/gy;
  const specifiers = [];
  let lastIndex = 0;
  while (lastIndex < stripped.length) {
    exportStmtRe.lastIndex = lastIndex;
    const match = exportStmtRe.exec(stripped);
    if (!match) return false;
    specifiers.push(match[1]);
    lastIndex = exportStmtRe.lastIndex;
    while (lastIndex < stripped.length && /\s/.test(stripped[lastIndex])) {
      lastIndex += 1;
    }
  }
  if (specifiers.length === 0) return false;

  for (const specifier of specifiers) {
    if (!specifier.startsWith(".")) continue; // Workspace/package re-export allowed.
    const resolved = resolveRelativeTarget(repoRoot, filePath, specifier);
    if (!resolved) return false;
    const targetOrigin = resolveOrigin(resolved);
    if (!isAgplOrigin(targetOrigin)) return false;
  }
  return true;
}

function loadBaselineManifestResolver(
  repoRoot,
  baseline,
  checkClient,
  checkVirgultum,
) {
  let resolveBaselineClient = () => null;
  if (checkClient) {
    try {
      const baseReuse = git(repoRoot, [
        "show",
        `${baseline}:${CLIENT_REUSE_PATH}`,
      ]);
      resolveBaselineClient = buildClientMatcher(parseReuseTomlText(baseReuse));
    } catch {
      resolveBaselineClient = () => null;
    }
  }
  let baselineVirgultumMap = new Map();
  if (checkVirgultum) {
    try {
      const baseSources = JSON.parse(
        git(repoRoot, ["show", `${baseline}:${VIRGULTUM_SOURCES_PATH}`]),
      );
      baselineVirgultumMap = buildVirgultumMap(baseSources);
    } catch {
      baselineVirgultumMap = new Map();
    }
  }
  return (file) =>
    file.startsWith("client/")
      ? resolveBaselineClient(file)
      : file.startsWith("virgultum/")
        ? (baselineVirgultumMap.get(file) ?? null)
        : null;
}

export function verifyCleanroom({
  repoRoot = DEFAULT_REPO_ROOT,
  scope = "all",
  headersOnly = false,
  baseline = DEFAULT_BASELINE_COMMIT,
  wave2Baseline = baseline === DEFAULT_BASELINE_COMMIT
    ? WAVE2_BASELINE_COMMIT
    : baseline,
} = {}) {
  if (!["client", "virgultum", "all"].includes(scope)) {
    throw new Error(
      `Unsupported --scope '${scope}' (use client|virgultum|all)`,
    );
  }

  const checkClient = scope === "client" || scope === "all";
  const checkVirgultum = scope === "virgultum" || scope === "all";
  const violations = [];

  const resolveCurrentClient =
    checkClient && existsSync(join(repoRoot, CLIENT_REUSE_PATH))
      ? buildClientMatcher(
          parseReuseTomlText(
            readFileSync(join(repoRoot, CLIENT_REUSE_PATH), "utf8"),
          ),
        )
      : () => null;
  const currentVirgultumMap =
    checkVirgultum && existsSync(join(repoRoot, VIRGULTUM_SOURCES_PATH))
      ? buildVirgultumMap(
          JSON.parse(
            readFileSync(join(repoRoot, VIRGULTUM_SOURCES_PATH), "utf8"),
          ),
        )
      : new Map();
  const resolveCurrentVirgultum = (file) =>
    currentVirgultumMap.get(file) ?? null;

  const resolveCurrent = (file) =>
    file.startsWith("client/")
      ? resolveCurrentClient(file)
      : file.startsWith("virgultum/")
        ? resolveCurrentVirgultum(file)
        : null;

  // Rule 1: Top-of-file SPDX-License-Identifier contradiction check across
  // entire client/ and/or virgultum/.
  const headerRoots = [];
  if (checkClient && existsSync(join(repoRoot, "client")))
    headerRoots.push("client");
  if (checkVirgultum && existsSync(join(repoRoot, "virgultum"))) {
    headerRoots.push("virgultum");
  }
  const allHeaderFiles = listCurrentFiles(repoRoot, headerRoots);
  for (const file of allHeaderFiles) {
    const manifestEntry = resolveCurrent(file);
    if (!manifestEntry || !manifestEntry.licenseExpression) continue;
    const headerLicenses = parseTopOfFileSpdxLicenses(
      readFileSync(join(repoRoot, file)),
    );
    if (headerLicenses.length === 0) continue;
    for (const lic of headerLicenses) {
      if (lic !== manifestEntry.licenseExpression) {
        violations.push({
          rule: "Rule 1 (SPDX header contradicts manifest)",
          file,
          baselineFile: null,
          metrics: {
            headerLicense: lic,
            manifestLicense: manifestEntry.licenseExpression,
            manifestOrigin: manifestEntry.origin,
          },
        });
      }
    }
  }

  if (headersOnly) {
    return { violations, auditedCount: allHeaderFiles.length };
  }

  if (!hasGitBaseline(repoRoot, baseline)) {
    throw new Error(
      `Provenance baseline commit '${baseline}' is missing from Git history (shallow clone?). Fetch commit '${baseline}' or use --headers-only for archive header verification.`,
    );
  }
  if (wave2Baseline !== baseline && !hasGitBaseline(repoRoot, wave2Baseline)) {
    throw new Error(
      `Provenance Wave-2 baseline commit '${wave2Baseline}' is missing from Git history (shallow clone?). Fetch commit '${wave2Baseline}' or use --headers-only for archive header verification.`,
    );
  }

  const resolveWave1Baseline = loadBaselineManifestResolver(
    repoRoot,
    baseline,
    checkClient,
    checkVirgultum,
  );
  const resolveWave2Baseline =
    wave2Baseline === baseline
      ? resolveWave1Baseline
      : loadBaselineManifestResolver(
          repoRoot,
          wave2Baseline,
          checkClient,
          checkVirgultum,
        );

  const wave1Subtrees = [
    ...(checkClient ? CLIENT_MONITORED_SUBTREES : []),
    ...(checkVirgultum ? VIRGULTUM_MONITORED_SUBTREES : []),
  ];
  const wave2Subtrees = [
    ...(checkClient ? CLIENT_WAVE2_MONITORED_SUBTREES : []),
    ...(checkVirgultum ? VIRGULTUM_WAVE2_MONITORED_SUBTREES : []),
  ];
  const activeSubtrees = [...wave1Subtrees, ...wave2Subtrees];
  // Per-wave baseline resolution: Wave-2 subtrees use wave2Baseline for both
  // Rule 2 (isMitOrigin) and the existing-AGPL exemption (isAgplOrigin), while
  // Wave-1 subtrees remain pinned to baseline.
  const resolveBaseline = (file) =>
    wave2Subtrees.some((prefix) => file.startsWith(prefix))
      ? resolveWave2Baseline(file)
      : resolveWave1Baseline(file);

  const subtreeFiles = listCurrentFiles(repoRoot, activeSubtrees);
  let auditedCount = 0;

  for (const file of subtreeFiles) {
    if (!CODE_EXTENSIONS.has(extname(file))) continue;
    const currentEntry = resolveCurrent(file);
    if (!isAgplOrigin(currentEntry)) continue;
    const baseEntry = resolveBaseline(file);
    // Files that were already M0/C0 AGPL at baseline are outside rewrite scope.
    if (isAgplOrigin(baseEntry)) continue;

    const subtree = activeSubtrees.find((prefix) => file.startsWith(prefix));
    if (!subtree) continue;
    auditedCount += 1;

    const rawBytes = readFileSync(join(repoRoot, file));
    if (rawBytes.includes(0)) continue;
    const sourceText = rawBytes.toString("utf8");

    // Rule 2: Unconditional ban on in-place MIT -> AGPL header swaps, with the
    // sole exception of syntactically pure AGPL index.ts(x) barrels.
    if (isMitOrigin(baseEntry)) {
      if (isPureAgplBarrel(repoRoot, file, sourceText, resolveCurrent)) {
        continue;
      }
      violations.push({
        rule: "Rule 2 (In-place MIT -> AGPL header swap forbidden)",
        file,
        baselineFile: file,
        metrics: {
          baselineOrigin: baseEntry.origin,
          baselineLicense: baseEntry.licenseExpression,
          currentOrigin: currentEntry.origin,
          currentLicense: currentEntry.licenseExpression,
        },
      });
    }
  }

  return { violations, auditedCount };
}

function formatViolations(violations) {
  const lines = [];
  for (const v of violations) {
    lines.push(`FAIL: ${v.file}`);
    lines.push(`  Rule:          ${v.rule}`);
    if (v.baselineFile) {
      lines.push(`  Baseline MIT:  ${v.baselineFile}`);
    }
    lines.push(`  Metrics:       ${JSON.stringify(v.metrics)}`);
  }
  return lines.join("\n");
}

function runSelfTest() {
  const root = mkdtempSync(join(tmpdir(), "myoxus-provenance-selftest-"));
  const write = (relPath, content) => {
    const abs = join(root, relPath);
    mkdirSync(dirname(abs), { recursive: true });
    writeFileSync(abs, content, "utf8");
  };

  try {
    // 1. Initialize fixture Git repo with baseline MIT files.
    git(root, ["init", "-q"]);
    git(root, ["config", "user.email", "test@myoxus.local"]);
    git(root, ["config", "user.name", "Myoxus Self-Test"]);

    const mitSource = [
      'import { alphaService } from "./alpha";',
      "",
      "export function computeWorkspaceLayout(records: Array<{ id: string; score: number }>) {",
      "  const filtered = records.filter((entry) => entry.score > 10 && entry.id.length > 0);",
      "  const sorted = filtered.slice().sort((left, right) => right.score - left.score);",
      "  const grouped = new Map<string, number>();",
      "  for (const currentItem of sorted) {",
      "    const bucketKey = currentItem.id.slice(0, 4).toUpperCase();",
      "    const previousScore = grouped.get(bucketKey) ?? 0;",
      "    grouped.set(bucketKey, previousScore + currentItem.score * 2);",
      "  }",
      "  return grouped;",
      "}",
      "",
    ].join("\n");

    const barrelPath = "client/libs/core/src/desktop/dialogs/index.ts";
    const inPlacePath = "client/libs/core/src/desktop/dialogs/legacy-dialog.ts";
    const virgultumMitPath = "virgultum/integration-test/src/old-worker.ts";
    const cssPath = "client/libs/core/src/desktop/dialogs/clean.css";

    write(
      barrelPath,
      'export { computeWorkspaceLayout } from "./legacy-dialog";\n',
    );
    write(inPlacePath, mitSource);
    write(virgultumMitPath, "export const workerVersion = 1;\n");
    write(
      cssPath,
      "/* SPDX-License-Identifier: AGPL-3.0-or-later */\n.clean { display: block; }\n",
    );

    const writeReuse = (mitPaths, agplPaths) => {
      const blocks = [];
      if (mitPaths.length > 0) {
        blocks.push(
          [
            "[[annotations]]",
            `path = [${mitPaths.map((p) => JSON.stringify(p.replace(/^client\//, ""))).join(", ")}]`,
            'precedence = "override"',
            'X-Myoxus-Origin = "F1"',
            'SPDX-License-Identifier = "MIT"',
          ].join("\n"),
        );
      }
      if (agplPaths.length > 0) {
        blocks.push(
          [
            "[[annotations]]",
            `path = [${agplPaths.map((p) => JSON.stringify(p.replace(/^client\//, ""))).join(", ")}]`,
            'precedence = "override"',
            'X-Myoxus-Origin = "M0"',
            'SPDX-License-Identifier = "AGPL-3.0-or-later"',
          ].join("\n"),
        );
      }
      write(CLIENT_REUSE_PATH, blocks.join("\n\n") + "\n");
    };

    const writeVirgultumSources = (mitPaths, agplPaths) => {
      write(
        VIRGULTUM_SOURCES_PATH,
        JSON.stringify({
          annotations: [
            {
              origin: "F1",
              licenseExpression: "MIT",
              files: mitPaths.map((path) => ({ path })),
            },
            {
              origin: "M0",
              licenseExpression: "AGPL-3.0-or-later",
              files: agplPaths.map((path) => ({ path })),
            },
          ],
        }),
      );
    };

    writeReuse([barrelPath, inPlacePath], [cssPath]);
    writeVirgultumSources([virgultumMitPath], []);

    git(root, ["add", "-A"]);
    git(root, ["commit", "-q", "-m", "baseline"]);
    const baselineSha = git(root, ["rev-parse", "HEAD"]).trim();

    // Case A: Baseline clean state (with CSS block SPDX + copyright-only comment).
    write(inPlacePath, "// Copyright 2022-2026 TOEVERYTHING\n" + mitSource);
    let res = verifyCleanroom({
      repoRoot: root,
      scope: "all",
      baseline: baselineSha,
    });
    assert.equal(
      res.violations.length,
      0,
      `Expected clean baseline, got: ${formatViolations(res.violations)}`,
    );

    // Case B: Rule 1 — contradictory SPDX header despite REUSE.toml override.
    write(
      inPlacePath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\n" + mitSource,
    );
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === inPlacePath && v.rule.includes("Rule 1"),
      ),
      "Expected Rule 1 failure for contradictory SPDX header",
    );
    // Also verify --headers-only catches Rule 1 without needing Git.
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      headersOnly: true,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === inPlacePath && v.rule.includes("Rule 1"),
      ),
      "Expected --headers-only to catch contradictory SPDX header",
    );
    write(inPlacePath, mitSource);

    // Case C: Rule 2 — in-place MIT -> AGPL header swap must fail (both scopes).
    write(
      inPlacePath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\n" + mitSource,
    );
    writeReuse([barrelPath], [cssPath, inPlacePath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === inPlacePath && v.rule.includes("Rule 2"),
      ),
      "Expected Rule 2 failure for in-place MIT -> AGPL swap in client",
    );

    write(
      virgultumMitPath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\nexport const workerVersion = 1;\n",
    );
    writeVirgultumSources([], [virgultumMitPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "virgultum",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === virgultumMitPath && v.rule.includes("Rule 2"),
      ),
      "Expected Rule 2 failure for in-place MIT -> AGPL swap in virgultum",
    );
    write(virgultumMitPath, "export const workerVersion = 1;\n");
    writeVirgultumSources([virgultumMitPath], []);

    // Case D: Rule 2 pure barrel exception (index.ts targeting verified M0 AGPL).
    const cleanNewPath = "client/libs/core/src/desktop/dialogs/clean-engine.ts";
    write(
      cleanNewPath,
      [
        "// SPDX-License-Identifier: AGPL-3.0-or-later",
        "export interface DialogStep { readonly id: string; readonly title: string; }",
        "export const DIALOG_STEPS: readonly DialogStep[] = [{ id: 'pick', title: 'Pick' }];",
        "export function findStepIndex(id: string): number {",
        "  return DIALOG_STEPS.findIndex((step) => step.id === id);",
        "}",
        "",
      ].join("\n"),
    );
    write(
      barrelPath,
      '// SPDX-License-Identifier: AGPL-3.0-or-later\nexport { DIALOG_STEPS, findStepIndex } from "./clean-engine";\n',
    );
    write(inPlacePath, mitSource);
    writeReuse([inPlacePath], [cssPath, barrelPath, cleanNewPath]);
    git(root, ["add", cleanNewPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.equal(
      res.violations.length,
      0,
      `Expected pure AGPL barrel + new M0 module to pass, got: ${formatViolations(res.violations)}`,
    );

    // Case D2: Barrel containing local logic must FAIL Rule 2.
    write(
      barrelPath,
      '// SPDX-License-Identifier: AGPL-3.0-or-later\nexport { findStepIndex } from "./clean-engine";\nexport const extra = 1;\n',
    );
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === barrelPath && v.rule.includes("Rule 2"),
      ),
      "Expected impure barrel with local declaration to fail Rule 2",
    );
    write(
      barrelPath,
      '// SPDX-License-Identifier: AGPL-3.0-or-later\nexport { DIALOG_STEPS, findStepIndex } from "./clean-engine";\n',
    );

    // Case E: Provenance-only guarantee — a new M0 AGPL module carrying shared
    // domain contracts or post-cutoff Myoxus logic MUST NOT be rejected by
    // text-similarity or line-overlap heuristics.
    const carriedLogicPath =
      "client/libs/core/src/desktop/dialogs/myoxus-layout.ts";
    write(
      carriedLogicPath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\n" + mitSource,
    );
    writeReuse(
      [inPlacePath],
      [cssPath, barrelPath, cleanNewPath, carriedLogicPath],
    );
    git(root, ["add", carriedLogicPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.equal(
      res.violations.length,
      0,
      `Expected provenance-only check to pass without text-similarity false positives, got: ${formatViolations(res.violations)}`,
    );

    // Case H: Missing baseline commit must fail closed.
    assert.throws(
      () =>
        verifyCleanroom({
          repoRoot: root,
          scope: "all",
          baseline: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
        }),
      /missing from Git history/,
    );

    // Case I: Multi-wave baseline — Wave-2 subtrees resolve against wave2Baseline
    // for both Rule 2 and existing-AGPL exemption.
    const wave2MitPath = "client/libs/core/src/components/tags/legacy-tag.ts";
    const wave2ExistingAgplPath =
      "client/libs/core/src/components/tags/existing-agpl.ts";
    const wave2MitSource =
      "export function collectActiveTags(tags: string[]) { return tags.filter(Boolean); }\n";
    const wave2ExistingAgplSource =
      "// SPDX-License-Identifier: AGPL-3.0-or-later\nexport const PREEXISTING_WAVE2_TAG_COLORS = ['blue', 'green', 'amber'] as const;\n";

    rmSync(join(root, carriedLogicPath), { force: true });
    write(inPlacePath, mitSource);
    write(wave2MitPath, wave2MitSource);
    write(wave2ExistingAgplPath, wave2ExistingAgplSource);
    writeReuse(
      [inPlacePath, wave2MitPath],
      [cssPath, barrelPath, cleanNewPath, wave2ExistingAgplPath],
    );
    writeVirgultumSources([virgultumMitPath], []);
    git(root, ["add", "-A"]);
    git(root, ["commit", "-q", "-m", "wave2-baseline"]);
    const wave2BaselineSha = git(root, ["rev-parse", "HEAD"]).trim();

    // I1: Clean state with pre-existing Wave-2 AGPL file (created after baselineSha)
    // passes with 0 violations.
    res = verifyCleanroom({
      repoRoot: root,
      scope: "all",
      baseline: baselineSha,
      wave2Baseline: wave2BaselineSha,
    });
    assert.equal(
      res.violations.length,
      0,
      `Expected clean multi-wave state, got: ${formatViolations(res.violations)}`,
    );

    // I2: In-place MIT -> AGPL header swap on a Wave-2 subtree file fails Rule 2.
    write(
      wave2MitPath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\n" + wave2MitSource,
    );
    writeReuse(
      [inPlacePath],
      [cssPath, barrelPath, cleanNewPath, wave2ExistingAgplPath, wave2MitPath],
    );
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
      wave2Baseline: wave2BaselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === wave2MitPath && v.rule.includes("Rule 2"),
      ),
      "Expected Wave-2 in-place MIT -> AGPL swap to fail Rule 2",
    );

    // I4: Missing wave2Baseline commit must fail closed.
    assert.throws(
      () =>
        verifyCleanroom({
          repoRoot: root,
          scope: "all",
          baseline: baselineSha,
          wave2Baseline: "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
        }),
      /Wave-2 baseline commit.*missing from Git history/,
    );
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function parseCliArgs(argv) {
  let scope = "all";
  let headersOnly = false;
  let selfTest = false;
  let baseline = DEFAULT_BASELINE_COMMIT;
  let wave2Baseline;
  let repoRoot = DEFAULT_REPO_ROOT;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--self-test") {
      selfTest = true;
    } else if (arg === "--headers-only") {
      headersOnly = true;
    } else if (arg === "--scope") {
      scope = argv[++i];
    } else if (arg.startsWith("--scope=")) {
      scope = arg.slice("--scope=".length);
    } else if (arg === "--baseline") {
      baseline = argv[++i];
    } else if (arg.startsWith("--baseline=")) {
      baseline = arg.slice("--baseline=".length);
    } else if (arg === "--wave2-baseline") {
      wave2Baseline = argv[++i];
    } else if (arg.startsWith("--wave2-baseline=")) {
      wave2Baseline = arg.slice("--wave2-baseline=".length);
    } else if (arg === "--repo") {
      repoRoot = resolve(argv[++i]);
    } else if (arg.startsWith("--repo=")) {
      repoRoot = resolve(arg.slice("--repo=".length));
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return { scope, headersOnly, selfTest, baseline, wave2Baseline, repoRoot };
}

if (
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const opts = parseCliArgs(process.argv.slice(2));
  if (opts.selfTest) {
    runSelfTest();
    console.log("verify-cleanroom-agpl-rewrites self-test passed.");
    process.exit(0);
  }
  const { violations, auditedCount } = verifyCleanroom(opts);
  if (violations.length > 0) {
    console.error(formatViolations(violations));
    console.error(
      `\nProvenance verification FAILED (${opts.scope}): ${violations.length} violation(s) across ${auditedCount} audited path(s).`,
    );
    process.exit(1);
  }
  console.log(
    `Provenance verification passed (${opts.scope}): 0 violations across ${auditedCount} audited path(s).`,
  );
}
