#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later

set -euo pipefail

STATIC_ROOT="${1:-}"

fail() {
  echo "[FAIL] $*" >&2
  exit 1
}

[ -n "$STATIC_ROOT" ] || fail "static root argument is required"
[ -d "$STATIC_ROOT" ] || fail "static root does not exist: $STATIC_ROOT"

map_file="$(find "$STATIC_ROOT" -type f -name '*.map' -print -quit)"
[ -z "$map_file" ] || fail "public static root contains a source map: $map_file"

reference_file="$(
  grep -R -I -l -E \
    --include='*.js' \
    --include='*.mjs' \
    --include='*.cjs' \
    --include='*.css' \
    '/(/|\*)[#@][[:space:]]*sourceMappingURL[[:space:]]*=' \
    "$STATIC_ROOT" 2>/dev/null | head -n 1 || true
)"
[ -z "$reference_file" ] ||
  fail "public bundle contains a dangling sourceMappingURL reference: $reference_file"

# Guard Web core routes against silently pulling heavy optional runtimes (PDF.js,
# Shiki Oniguruma WASM / grammars, Mermaid, ELK, Cytoscape, KaTeX, charts, 3D,
# BPMN, DOCX, etc.) into their eager `Promise.all([...])` route-entry chunks.
if [ -d "$STATIC_ROOT/js" ] && command -v node >/dev/null 2>&1; then
  node - "$STATIC_ROOT/js" <<'NODE' || fail "core Web route eagerly pulls a forbidden lazy runtime chunk"
const fs = require("node:fs");
const path = require("node:path");

const jsDir = process.argv[2];
const files = fs.readdirSync(jsDir).filter((f) => f.endsWith(".js"));
const indexFile = files.find((f) => /^index\.[0-9a-f]+\.js$/.test(f));
const runtimeFile = files.find((f) => /^runtime\.[0-9a-f]+\.js$/.test(f));
if (!indexFile || !runtimeFile) process.exit(0);

const indexSrc = fs.readFileSync(path.join(jsDir, indexFile), "utf8");
if (!indexSrc.includes('path:"/:pageId"')) process.exit(0);

const runtimeSrc = fs.readFileSync(path.join(jsDir, runtimeFile), "utf8");
const idToChunkName = new Map();
for (const match of runtimeSrc.matchAll(/(\d+):"([^"]+)"/g)) {
  const [, id, value] = match;
  if (value.startsWith("npm-async-")) idToChunkName.set(id, value);
}

const forbiddenPrefixes = [
  "npm-async-pdfjs-dist",
  "npm-async-@shikijs-oniguruma-wasm",
  "npm-async-@shikijs-langs-",
  "npm-async-@shikijs-themes-",
  "npm-async-mermaid",
  "npm-async-elkjs",
  "npm-async-cytoscape",
  "npm-async-katex",
  "npm-async-recharts",
  "npm-async-three",
  "npm-async-@xyflow",
  "npm-async-bpmn-js",
  "npm-async-diagram-js",
  "npm-async-docx",
  "npm-async-@myriaddreamin",
  "npm-async-@mantine-charts",
];

const violations = [];
for (const route of ["/:pageId", "/all", "/home"]) {
  const marker = `path:"${route}"`;
  const idx = indexSrc.indexOf(marker);
  if (idx < 0) continue;
  const thenIdx = indexSrc.indexOf(".then(", idx);
  if (thenIdx < 0) continue;
  const loaderExpr = indexSrc.slice(idx, thenIdx);
  for (const m of loaderExpr.matchAll(/\.e\((\d+)\)/g)) {
    const chunkName = idToChunkName.get(m[1]);
    if (!chunkName) continue;
    if (forbiddenPrefixes.some((prefix) => chunkName.startsWith(prefix))) {
      violations.push(`${route} eagerly loads ${chunkName} (chunk ${m[1]})`);
    }
  }
}

if (violations.length > 0) {
  console.error("[FAIL] Core Web route lazy-boundary violation(s):");
  for (const v of violations) console.error(`  - ${v}`);
  process.exit(1);
}
console.log("[PASS] core Web routes (/:pageId, /all, /home) exclude heavy optional async runtimes");
NODE
fi

echo "[PASS] public static root has no source maps or public map references: $STATIC_ROOT"
