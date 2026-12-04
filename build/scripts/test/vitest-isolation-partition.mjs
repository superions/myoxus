// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join, posix, relative, resolve } from "node:path";

const IGNORED_DIRS = new Set([
  ".git",
  ".tsbuild",
  ".vitest",
  "build",
  "dist",
  "node_modules",
  "out",
  "target",
]);

const SPEC_FILE_RE = /\.(?:spec|test)\.[cm]?[jt]sx?$/;

/**
 * Detects specs that mutate module registries, global objects, or process.env
 * and therefore require Vitest per-file isolation (`isolate: true`).
 * Specs without these patterns share worker module graphs (`isolate: false`),
 * avoiding repeated evaluation of React, Mantine, Virgultum, Yjs and i18n.
 */
export const ISOLATION_REQUIRED_PATTERN =
  /\bvi\.(?:mock|doMock|unmock|resetModules|importActual|importMock|stubGlobal|stubEnv|unstubAllGlobals)\b|\bObject\.defineProperty\s*\(\s*(?:globalThis|window|navigator|document)\b|\b(?:globalThis|window)\.[A-Za-z_$][\w$]*\s*=|\bprocess\.env\.[A-Za-z_$][\w$]*\s*=|\bdelete\s+process\.env\./;

function walkSpecFiles(absDir, rootDir, out) {
  if (!existsSync(absDir)) return;
  for (const entry of readdirSync(absDir, { withFileTypes: true })) {
    if (IGNORED_DIRS.has(entry.name)) continue;
    const absPath = join(absDir, entry.name);
    if (entry.isDirectory()) {
      walkSpecFiles(absPath, rootDir, out);
    } else if (SPEC_FILE_RE.test(entry.name)) {
      out.push(relative(rootDir, absPath).split("\\").join(posix.sep));
    }
  }
}

/**
 * Scans `scanDirs` (relative to `rootDir`) and returns sorted root-relative
 * POSIX paths of spec files that require `isolate: true`.
 */
export function findIsolatedSpecFiles(rootDir, scanDirs) {
  const candidates = [];
  for (const dir of scanDirs) {
    walkSpecFiles(resolve(rootDir, dir), rootDir, candidates);
  }
  const isolated = [];
  for (const relPath of candidates) {
    const source = readFileSync(resolve(rootDir, relPath), "utf8");
    if (ISOLATION_REQUIRED_PATTERN.test(source)) {
      isolated.push(relPath);
    }
  }
  isolated.sort();
  return isolated;
}
