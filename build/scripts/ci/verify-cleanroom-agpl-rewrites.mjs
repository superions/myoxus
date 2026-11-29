#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * Deterministic anti-pseudo-relicensing ("cleanroom") provenance verifier.
 *
 * Enforces four invariants across client/ and virgultum/:
 *   Rule 1: No contradictory top-of-file SPDX-License-Identifier headers vs.
 *           effective client/REUSE.toml or virgultum/provenance/sources.json.
 *   Rule 2: No in-place MIT -> AGPL header swaps at paths classified F1/F2
 *           at the pinned baseline commit (except syntactically pure AGPL
 *           index.ts(x) barrels targeting verified M0/C0 modules or packages).
 *   Rule 3: No copy-paste splits, git-mv renames, or variable-rename ports of
 *           baseline F1/F2 MIT files into new M0/C0 AGPL files within monitored
 *           subtrees.
 *   Rule 4: Actionable per-violation diagnostics (path, rule, baseline MIT
 *           source, metrics, and first copied block).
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

const JS_TS_KEYWORDS = new Set([
  "async",
  "await",
  "break",
  "case",
  "catch",
  "class",
  "const",
  "continue",
  "default",
  "delete",
  "do",
  "else",
  "export",
  "extends",
  "false",
  "finally",
  "for",
  "from",
  "function",
  "if",
  "import",
  "in",
  "instanceof",
  "let",
  "new",
  "null",
  "of",
  "return",
  "super",
  "switch",
  "this",
  "throw",
  "true",
  "try",
  "typeof",
  "undefined",
  "var",
  "while",
  "yield",
]);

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

function isTestFile(filePath) {
  return /\.(?:spec|test)\.[cm]?[jt]sx?$/.test(filePath);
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

/**
 * Strip top-level single- and multi-line ES `import ... from "...";` and
 * side-effect `import "...";` statements from comment-stripped source.
 */
export function stripImportBlocks(commentStripped) {
  const lines = commentStripped.split(/\r?\n/);
  const result = [];
  let inImport = false;
  for (const line of lines) {
    const trimmed = line.trim();
    if (!inImport) {
      if (
        /^import\s+["'][^"']+["']\s*;?\s*$/.test(trimmed) ||
        /^import\b.*\bfrom\s+["'][^"']+["']\s*;?\s*$/.test(trimmed)
      ) {
        continue;
      }
      if (/^import\b/.test(trimmed) && !/^import\s*\(/.test(trimmed)) {
        inImport = true;
        continue;
      }
      result.push(line);
    } else {
      if (/\bfrom\s+["'][^"']+["']\s*;?\s*$/.test(trimmed)) {
        inImport = false;
      }
    }
  }
  return result.join("\n");
}

function normalizeLine(line) {
  return line.trim().replace(/\s+/g, " ");
}

function extractNormalizedLines(text, minLength = 1) {
  const out = [];
  for (const raw of text.split(/\r?\n/)) {
    const norm = normalizeLine(raw);
    if (norm.length >= minLength) out.push(norm);
  }
  return out;
}

/**
 * Tokenize stripped body into identifier-normalized lexical shape tokens for
 * 5-gram Jaccard/Dice comparison (catches variable-rename ports).
 */
export function tokenizeShape(text) {
  const tokens = [];
  let i = 0;
  const len = text.length;
  while (i < len) {
    const ch = text[i];
    if (/\s/.test(ch)) {
      i += 1;
      continue;
    }
    if (ch === "'" || ch === '"' || ch === "`") {
      const q = ch;
      i += 1;
      while (i < len && text[i] !== q) {
        if (text[i] === "\\") i += 2;
        else i += 1;
      }
      i += 1;
      tokens.push("STR");
      continue;
    }
    if (/[0-9]/.test(ch)) {
      while (i < len && /[0-9a-fA-FxXoObB._eE+-]/.test(text[i])) i += 1;
      tokens.push("NUM");
      continue;
    }
    if (/[A-Za-z_$]/.test(ch)) {
      const start = i;
      while (i < len && /[A-Za-z0-9_$]/.test(text[i])) i += 1;
      const word = text.slice(start, i);
      tokens.push(JS_TS_KEYWORDS.has(word) ? word : "ID");
      continue;
    }
    const two = text.slice(i, i + 2);
    const three = text.slice(i, i + 3);
    if (
      three === "===" ||
      three === "!==" ||
      three === "..." ||
      three === ">>>"
    ) {
      tokens.push(three);
      i += 3;
      continue;
    }
    if (
      two === "=>" ||
      two === "==" ||
      two === "!=" ||
      two === "<=" ||
      two === ">=" ||
      two === "&&" ||
      two === "||" ||
      two === "??" ||
      two === "?." ||
      two === "++" ||
      two === "--" ||
      two === "+=" ||
      two === "-="
    ) {
      tokens.push(two);
      i += 2;
      continue;
    }
    tokens.push(ch);
    i += 1;
  }
  return tokens;
}

function buildFiveGramSet(tokens) {
  const grams = new Set();
  for (let i = 0; i + 5 <= tokens.length; i += 1) {
    grams.add(
      `${tokens[i]} ${tokens[i + 1]} ${tokens[i + 2]} ${tokens[i + 3]} ${tokens[i + 4]}`,
    );
  }
  return grams;
}

function setOverlapMetrics(setA, setB) {
  if (setA.size === 0 || setB.size === 0) return { jaccard: 0, dice: 0 };
  let intersection = 0;
  const [smaller, larger] =
    setA.size <= setB.size ? [setA, setB] : [setB, setA];
  for (const item of smaller) {
    if (larger.has(item)) intersection += 1;
  }
  const union = setA.size + setB.size - intersection;
  return {
    jaccard: union > 0 ? intersection / union : 0,
    dice: (2 * intersection) / (setA.size + setB.size),
  };
}

function multisetLineMatchRatio(targetLines, baselineCounts) {
  if (targetLines.length === 0) return 0;
  const seen = new Map();
  let matched = 0;
  for (const line of targetLines) {
    const avail = baselineCounts.get(line) ?? 0;
    const used = seen.get(line) ?? 0;
    if (used < avail) {
      matched += 1;
      seen.set(line, used + 1);
    }
  }
  return matched / targetLines.length;
}

/**
 * Find the longest contiguous run of identical normalized non-trivial body
 * lines shared between `targetLines` and `baselineLines`.
 */
function longestContiguousMatch(targetLines, baselineLines, baselineIndex) {
  let bestLen = 0;
  let bestStart = -1;
  for (let i = 0; i < targetLines.length; i += 1) {
    const positions = baselineIndex.get(targetLines[i]);
    if (!positions) continue;
    for (const j of positions) {
      // Only start a run when the preceding pair didn't match.
      if (i > 0 && j > 0 && targetLines[i - 1] === baselineLines[j - 1]) {
        continue;
      }
      let run = 1;
      while (
        i + run < targetLines.length &&
        j + run < baselineLines.length &&
        targetLines[i + run] === baselineLines[j + run]
      ) {
        run += 1;
      }
      if (run > bestLen) {
        bestLen = run;
        bestStart = i;
      }
    }
  }
  return {
    length: bestLen,
    block: bestLen > 0 ? targetLines.slice(bestStart, bestStart + bestLen) : [],
  };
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

function batchReadGitObjects(repoRoot, baseline, paths) {
  const results = new Map();
  if (paths.length === 0) return results;
  const input = paths.map((p) => `${baseline}:${p}\n`).join("");
  const raw = execFileSync("git", ["cat-file", "--batch"], {
    cwd: repoRoot,
    input,
    maxBuffer: 256 * 1024 * 1024,
  });
  let offset = 0;
  for (const path of paths) {
    const nl = raw.indexOf(10, offset);
    if (nl === -1) break;
    const header = raw.subarray(offset, nl).toString("utf8");
    offset = nl + 1;
    if (header.endsWith(" missing")) continue;
    const parts = header.split(" ");
    const size = Number(parts[2]);
    const content = raw.subarray(offset, offset + size);
    offset += size + 1; // trailing LF
    if (!content.includes(0)) {
      results.set(path, content.toString("utf8"));
    }
  }
  return results;
}

function prepareBaselineFile(path, content) {
  const noComments = stripCommentsPreserveStrings(content);
  const allNormLines = extractNormalizedLines(noComments, 1);
  const allLineCounts = new Map();
  for (const l of allNormLines) {
    allLineCounts.set(l, (allLineCounts.get(l) ?? 0) + 1);
  }
  const body = stripImportBlocks(noComments);
  const nonTrivialLines = extractNormalizedLines(body, 20);
  const lineIndex = new Map();
  for (let i = 0; i < nonTrivialLines.length; i += 1) {
    const l = nonTrivialLines[i];
    const list = lineIndex.get(l) ?? [];
    list.push(i);
    lineIndex.set(l, list);
  }
  const fiveGrams = buildFiveGramSet(tokenizeShape(body));
  return {
    path,
    allLineCounts,
    nonTrivialLines,
    lineIndex,
    fiveGrams,
  };
}

function scopeForPath(filePath) {
  return filePath.startsWith("client/")
    ? "client"
    : filePath.startsWith("virgultum/")
      ? "virgultum"
      : null;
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

function loadBaselineScopeData(repoRoot, waveSpecs) {
  const byScope = new Map([
    ["client", { files: [], unionNonTrivial: new Set() }],
    ["virgultum", { files: [], unionNonTrivial: new Set() }],
  ]);
  const seenPaths = new Set();

  for (const { baseline, subtrees, resolveBaseline } of waveSpecs) {
    const wavePaths = [];
    for (const subtree of subtrees) {
      let tracked = [];
      try {
        tracked = git(repoRoot, [
          "ls-tree",
          "-r",
          "--name-only",
          "-z",
          baseline,
          "--",
          subtree,
        ])
          .split("\0")
          .filter(Boolean);
      } catch {
        tracked = [];
      }
      for (const file of tracked) {
        if (seenPaths.has(file)) continue;
        if (!CODE_EXTENSIONS.has(extname(file))) continue;
        const entry = resolveBaseline(file);
        if (!isMitOrigin(entry)) continue;
        seenPaths.add(file);
        wavePaths.push(file);
      }
    }

    const contents = batchReadGitObjects(repoRoot, baseline, wavePaths);
    for (const [path, content] of contents.entries()) {
      const scopeKey = scopeForPath(path);
      const bucket = scopeKey ? byScope.get(scopeKey) : null;
      if (!bucket) continue;
      const prepared = prepareBaselineFile(path, content);
      bucket.files.push(prepared);
      for (const l of prepared.nonTrivialLines) {
        bucket.unionNonTrivial.add(l);
      }
    }
  }
  return byScope;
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
          firstBlock: [],
        });
      }
    }
  }

  if (headersOnly) {
    return { violations, auditedCount: allHeaderFiles.length };
  }

  if (!hasGitBaseline(repoRoot, baseline)) {
    throw new Error(
      `Cleanroom baseline commit '${baseline}' is missing from Git history (shallow clone?). Fetch commit '${baseline}' or use --headers-only for archive header verification.`,
    );
  }
  if (wave2Baseline !== baseline && !hasGitBaseline(repoRoot, wave2Baseline)) {
    throw new Error(
      `Cleanroom Wave-2 baseline commit '${wave2Baseline}' is missing from Git history (shallow clone?). Fetch commit '${wave2Baseline}' or use --headers-only for archive header verification.`,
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

  const baselinePool = loadBaselineScopeData(repoRoot, [
    {
      baseline,
      subtrees: wave1Subtrees,
      resolveBaseline: resolveWave1Baseline,
    },
    {
      baseline: wave2Baseline,
      subtrees: wave2Subtrees,
      resolveBaseline: resolveWave2Baseline,
    },
  ]);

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
        firstBlock: [],
      });
      continue;
    }

    // Rule 3: New M0/C0 AGPL file inside a monitored subtree — check scope-wide
    // against all baseline F1/F2 MIT files across all monitored subtrees of the
    // same scope (client or virgultum) to catch cross-subtree ports as well.
    const fileScope = scopeForPath(file);
    const bucket = fileScope ? baselinePool.get(fileScope) : null;
    if (!bucket || bucket.files.length === 0) continue;

    const noComments = stripCommentsPreserveStrings(sourceText);
    const allNormLines = extractNormalizedLines(noComments, 1);
    const body = stripImportBlocks(noComments);
    const nonTrivialLines = extractNormalizedLines(body, 20);
    const fiveGrams = buildFiveGramSet(tokenizeShape(body));
    const testFile = isTestFile(file);

    // 3a: Short-file / git mv guard (>= 4 non-comment lines including imports).
    let bestShortRatio = 0;
    let bestShortFile = null;
    if (allNormLines.length >= 4) {
      for (const baseFile of bucket.files) {
        const ratio = multisetLineMatchRatio(
          allNormLines,
          baseFile.allLineCounts,
        );
        if (ratio > bestShortRatio) {
          bestShortRatio = ratio;
          bestShortFile = baseFile.path;
        }
      }
    }

    // 3b: Contiguous non-trivial body block (all files, no line-count floor).
    let bestContig = { length: 0, block: [] };
    let bestContigFile = null;
    for (const baseFile of bucket.files) {
      const match = longestContiguousMatch(
        nonTrivialLines,
        baseFile.nonTrivialLines,
        baseFile.lineIndex,
      );
      if (match.length > bestContig.length) {
        bestContig = match;
        bestContigFile = baseFile.path;
      }
    }

    // 3c / 3d: Verbatim non-trivial line union ratio & 5-gram Jaccard / Dice.
    let verbatimUnionMatches = 0;
    for (const l of nonTrivialLines) {
      if (bucket.unionNonTrivial.has(l)) verbatimUnionMatches += 1;
    }
    const verbatimUnionRatio =
      nonTrivialLines.length > 0
        ? verbatimUnionMatches / nonTrivialLines.length
        : 0;

    let bestJaccard = 0;
    let bestJaccardFile = null;
    let bestDice = 0;
    let bestDiceFile = null;
    for (const baseFile of bucket.files) {
      const { jaccard, dice } = setOverlapMetrics(
        fiveGrams,
        baseFile.fiveGrams,
      );
      if (jaccard > bestJaccard) {
        bestJaccard = jaccard;
        bestJaccardFile = baseFile.path;
      }
      if (dice > bestDice) {
        bestDice = dice;
        bestDiceFile = baseFile.path;
      }
    }

    const contigThreshold = testFile ? 8 : 6;
    const reasons = [];
    let primaryBaseline = bestContigFile ?? bestDiceFile ?? bestShortFile;

    if (allNormLines.length >= 4 && bestShortRatio >= 0.85) {
      reasons.push(
        `Rule 3a (short-file/git-mv normalized line match ${(bestShortRatio * 100).toFixed(1)}% >= 85%)`,
      );
      primaryBaseline = bestShortFile;
    }
    if (bestContig.length >= contigThreshold) {
      reasons.push(
        `Rule 3b (contiguous non-trivial block ${bestContig.length} >= ${contigThreshold} lines)`,
      );
      if (!primaryBaseline || bestContigFile) primaryBaseline = bestContigFile;
    }
    if (!testFile && nonTrivialLines.length >= 15) {
      if (verbatimUnionRatio >= 0.3) {
        reasons.push(
          `Rule 3c (prod verbatim union ${(verbatimUnionRatio * 100).toFixed(1)}% >= 30%)`,
        );
      }
      if (bestJaccard >= 0.5) {
        reasons.push(
          `Rule 3c (prod 5-gram Jaccard ${bestJaccard.toFixed(3)} >= 0.500)`,
        );
        primaryBaseline = bestJaccardFile;
      }
      if (bestDice >= 0.58) {
        reasons.push(
          `Rule 3c (prod 5-gram Dice ${bestDice.toFixed(3)} >= 0.580)`,
        );
        primaryBaseline = bestDiceFile;
      }
    } else if (testFile && nonTrivialLines.length >= 20) {
      if (verbatimUnionRatio >= 0.45) {
        reasons.push(
          `Rule 3d (test verbatim union ${(verbatimUnionRatio * 100).toFixed(1)}% >= 45%)`,
        );
      }
      if (bestJaccard >= 0.6) {
        reasons.push(
          `Rule 3d (test 5-gram Jaccard ${bestJaccard.toFixed(3)} >= 0.600)`,
        );
        primaryBaseline = bestJaccardFile;
      }
    }

    if (reasons.length > 0) {
      violations.push({
        rule: reasons.join("; "),
        file,
        baselineFile: primaryBaseline,
        metrics: {
          allNormLines: allNormLines.length,
          shortMatchRatio: Number(bestShortRatio.toFixed(3)),
          nonTrivialBodyLines: nonTrivialLines.length,
          contiguousBlockLines: bestContig.length,
          verbatimUnionRatio: Number(verbatimUnionRatio.toFixed(3)),
          maxJaccard: Number(bestJaccard.toFixed(3)),
          maxDice: Number(bestDice.toFixed(3)),
        },
        firstBlock: bestContig.block.slice(0, 6),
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
    if (v.firstBlock.length > 0) {
      lines.push("  First copied block:");
      for (const b of v.firstBlock) {
        lines.push(`    | ${b}`);
      }
    }
  }
  return lines.join("\n");
}

function runSelfTest() {
  const root = mkdtempSync(join(tmpdir(), "myoxus-cleanroom-selftest-"));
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
      "  const summaryRows: Array<{ key: string; total: number }> = [];",
      "  for (const [bucketKey, totalScore] of grouped.entries()) {",
      "    if (totalScore >= 25) {",
      "      summaryRows.push({ key: bucketKey, total: totalScore });",
      "    }",
      "  }",
      "  const totalWeight = summaryRows.reduce((acc, item) => acc + item.total, 0);",
      "  const averageWeight = summaryRows.length > 0 ? totalWeight / summaryRows.length : 0;",
      "  const highPriority = summaryRows.filter((item) => item.total >= averageWeight);",
      "  const normalizedLabels = highPriority.map((item) => `${item.key}:${item.total}`);",
      "  const diagnosticBanner = normalizedLabels.join(' | ');",
      "  return { count: summaryRows.length, rows: summaryRows, averageWeight, diagnosticBanner };",
      "}",
      "",
    ].join("\n");

    const shortMit = [
      'import { WorkerRuntime } from "./runtime";',
      "const worker = new WorkerRuntime();",
      "self.addEventListener('message', (event) => {",
      "  worker.handleMessage(event.data);",
      "});",
      "",
    ].join("\n");

    const barrelPath = "client/libs/core/src/desktop/dialogs/index.ts";
    const inPlacePath = "client/libs/core/src/desktop/dialogs/legacy-dialog.ts";
    const shortMitPath = "virgultum/integration-test/src/old-worker.ts";
    const cssPath = "client/libs/core/src/desktop/dialogs/clean.css";

    write(
      barrelPath,
      'export { computeWorkspaceLayout } from "./legacy-dialog";\n',
    );
    write(inPlacePath, mitSource);
    write(shortMitPath, shortMit);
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
    writeVirgultumSources([shortMitPath], []);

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

    // Case C: Rule 2 — in-place MIT -> AGPL header swap must fail.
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
      "Expected Rule 2 failure for in-place MIT -> AGPL swap",
    );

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
      `Expected pure AGPL barrel + genuine cleanroom module to pass, got: ${formatViolations(res.violations)}`,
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

    // Case E: Rule 3c — variable-rename port caught by 5-gram token-shape Jaccard/Dice.
    const renamedPath = "client/libs/core/src/desktop/dialogs/renamed-port.ts";
    write(
      renamedPath,
      [
        "// SPDX-License-Identifier: AGPL-3.0-or-later",
        'import { betaService } from "./beta";',
        "",
        "export function buildProjectSummary(items: Array<{ uid: string; weight: number }>) {",
        "  const active = items.filter((row) => row.weight > 10 && row.uid.length > 0);",
        "  const ordered = active.slice().sort((first, second) => second.weight - first.weight);",
        "  const buckets = new Map<string, number>();",
        "  for (const node of ordered) {",
        "    const prefix = node.uid.slice(0, 4).toUpperCase();",
        "    const acc = buckets.get(prefix) ?? 0;",
        "    buckets.set(prefix, acc + node.weight * 2);",
        "  }",
        "  const output: Array<{ label: string; sum: number }> = [];",
        "  for (const [prefix, sumValue] of buckets.entries()) {",
        "    if (sumValue >= 25) {",
        "      output.push({ label: prefix, sum: sumValue });",
        "    }",
        "  }",
        "  const grandSum = output.reduce((memo, elem) => memo + elem.sum, 0);",
        "  const meanSum = output.length > 0 ? grandSum / output.length : 0;",
        "  const topEntries = output.filter((elem) => elem.sum >= meanSum);",
        "  const formattedTags = topEntries.map((elem) => `${elem.label}:${elem.sum}`);",
        "  const statusText = formattedTags.join(' | ');",
        "  return { total: output.length, entries: output, meanSum, statusText };",
        "}",
        "",
      ].join("\n"),
    );
    writeReuse([inPlacePath], [cssPath, barrelPath, cleanNewPath, renamedPath]);
    git(root, ["add", renamedPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === renamedPath && v.rule.includes("Rule 3c"),
      ),
      "Expected variable-rename port to fail Rule 3c",
    );

    // Case F: Rule 3b — copy-paste split (>= 6 contiguous non-trivial lines).
    const splitPath = "client/libs/core/src/desktop/dialogs/copied-split.ts";
    write(
      splitPath,
      [
        "// SPDX-License-Identifier: AGPL-3.0-or-later",
        "export function helperChunk(sorted: Array<{ id: string; score: number }>) {",
        "  const grouped = new Map<string, number>();",
        "  for (const currentItem of sorted) {",
        "    const bucketKey = currentItem.id.slice(0, 4).toUpperCase();",
        "    const previousScore = grouped.get(bucketKey) ?? 0;",
        "    grouped.set(bucketKey, previousScore + currentItem.score * 2);",
        "  }",
        "  const summaryRows: Array<{ key: string; total: number }> = [];",
        "  return summaryRows;",
        "}",
        "",
      ].join("\n"),
    );
    writeReuse([inPlacePath], [cssPath, barrelPath, cleanNewPath, splitPath]);
    git(root, ["add", splitPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === splitPath && v.rule.includes("Rule 3b"),
      ),
      "Expected copy-paste split to fail Rule 3b",
    );

    // Case F2: Rule 3 cross-subtree port — copying baseline MIT code from
    // desktop/dialogs/ into a different monitored client subtree must fail.
    const crossSubtreePath =
      "client/libs/core/src/components/page-list/cross-subtree-port.ts";
    write(
      crossSubtreePath,
      [
        "// SPDX-License-Identifier: AGPL-3.0-or-later",
        "export function crossSubtreeChunk(sorted: Array<{ id: string; score: number }>) {",
        "  const grouped = new Map<string, number>();",
        "  for (const currentItem of sorted) {",
        "    const bucketKey = currentItem.id.slice(0, 4).toUpperCase();",
        "    const previousScore = grouped.get(bucketKey) ?? 0;",
        "    grouped.set(bucketKey, previousScore + currentItem.score * 2);",
        "  }",
        "  const summaryRows: Array<{ key: string; total: number }> = [];",
        "  return summaryRows;",
        "}",
        "",
      ].join("\n"),
    );
    writeReuse(
      [inPlacePath],
      [cssPath, barrelPath, cleanNewPath, crossSubtreePath],
    );
    git(root, ["add", crossSubtreePath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) =>
          v.file === crossSubtreePath &&
          v.baselineFile === inPlacePath &&
          v.rule.includes("Rule 3b"),
      ),
      "Expected cross-subtree MIT port to fail Rule 3 against baseline MIT pool",
    );

    // Case G: Rule 3a — short-file git mv (virgultum scope).
    const movedShortPath = "virgultum/integration-test/src/new-worker.ts";
    write(
      movedShortPath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\n" + shortMit,
    );
    writeVirgultumSources([shortMitPath], [movedShortPath]);
    git(root, ["add", movedShortPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "virgultum",
      baseline: baselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) => v.file === movedShortPath && v.rule.includes("Rule 3a"),
      ),
      "Expected short-file git mv to fail Rule 3a",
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
    // for both Rule 2 and existing-AGPL exemption, while feeding the shared
    // scope-wide MIT pool for Rule 3.
    const wave2MitPath = "client/libs/core/src/components/tags/legacy-tag.ts";
    const wave2ExistingAgplPath =
      "client/libs/core/src/components/tags/existing-agpl.ts";
    const wave2MitSource = [
      "export function collectActiveTags(tags: Array<{ id: string; label: string; archived?: boolean }>) {",
      "  const visible = tags.filter((tag) => !tag.archived && tag.label.trim().length > 0);",
      "  const index = new Map<string, string>();",
      "  for (const tag of visible) {",
      "    const normalized = tag.label.trim().toLowerCase();",
      "    if (!index.has(normalized)) {",
      "      index.set(normalized, tag.id);",
      "    }",
      "  }",
      "  return [...index.entries()].map(([name, id]) => ({ id, name }));",
      "}",
      "",
    ].join("\n");
    const wave2ExistingAgplSource = [
      "// SPDX-License-Identifier: AGPL-3.0-or-later",
      "export const PREEXISTING_WAVE2_TAG_COLORS = ['blue', 'green', 'amber'] as const;",
      "",
    ].join("\n");

    // Reset clean state and commit a second baseline commit (wave2BaselineSha).
    rmSync(join(root, renamedPath), { force: true });
    rmSync(join(root, splitPath), { force: true });
    rmSync(join(root, crossSubtreePath), { force: true });
    rmSync(join(root, movedShortPath), { force: true });
    write(inPlacePath, mitSource);
    write(wave2MitPath, wave2MitSource);
    write(wave2ExistingAgplPath, wave2ExistingAgplSource);
    writeReuse(
      [inPlacePath, wave2MitPath],
      [cssPath, barrelPath, cleanNewPath, wave2ExistingAgplPath],
    );
    writeVirgultumSources([shortMitPath], []);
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

    // I3: Copying Wave-2 MIT code into a Wave-1 subtree AGPL file fails Rule 3
    // via the shared scope-wide baselinePool.
    const crossWavePortPath =
      "client/libs/core/src/desktop/dialogs/cross-wave-port.ts";
    write(wave2MitPath, wave2MitSource);
    write(
      crossWavePortPath,
      "// SPDX-License-Identifier: AGPL-3.0-or-later\n" + wave2MitSource,
    );
    writeReuse(
      [inPlacePath, wave2MitPath],
      [
        cssPath,
        barrelPath,
        cleanNewPath,
        wave2ExistingAgplPath,
        crossWavePortPath,
      ],
    );
    git(root, ["add", crossWavePortPath]);
    res = verifyCleanroom({
      repoRoot: root,
      scope: "client",
      baseline: baselineSha,
      wave2Baseline: wave2BaselineSha,
    });
    assert.ok(
      res.violations.some(
        (v) =>
          v.file === crossWavePortPath &&
          v.baselineFile === wave2MitPath &&
          v.rule.includes("Rule 3"),
      ),
      "Expected cross-wave MIT copy into Wave-1 subtree to fail Rule 3",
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
      `\nCleanroom verification FAILED (${opts.scope}): ${violations.length} violation(s) across ${auditedCount} audited path(s).`,
    );
    process.exit(1);
  }
  console.log(
    `Cleanroom verification passed (${opts.scope}): 0 violations across ${auditedCount} audited path(s).`,
  );
}
