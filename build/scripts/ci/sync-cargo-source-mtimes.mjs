#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
//
// Preserves Cargo incremental reuse across fresh checkouts sharing a persistent
// target cache without risking stale artifacts on reverted/older commits:
// - Files whose SHA-256 matches the last successful build keep their recorded
//   mtime so unchanged workspace/vendored crates stay Fresh.
// - New, changed, or reverted files receive a timestamp strictly newer than
//   any previously recorded build mtime so Cargo is guaranteed to rebuild them.
// The caller must only promote the pending state file after `cargo build` exits 0.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

const SKIP_DIRS = new Set([".git", "target", "node_modules"]);

function sha256File(filePath) {
  return createHash("sha256").update(fs.readFileSync(filePath)).digest("hex");
}

function collectFiles(inputs) {
  const results = [];
  const visit = (targetPath) => {
    const stat = fs.lstatSync(targetPath);
    if (stat.isSymbolicLink()) return;
    if (stat.isDirectory()) {
      const entries = fs.readdirSync(targetPath).sort();
      for (const entry of entries) {
        if (SKIP_DIRS.has(entry)) continue;
        visit(path.join(targetPath, entry));
      }
      return;
    }
    if (stat.isFile()) {
      results.push(path.resolve(targetPath));
    }
  };
  for (const input of inputs) {
    if (!fs.existsSync(input)) {
      throw new Error(`Cargo source input does not exist: ${input}`);
    }
    visit(input);
  }
  return Array.from(new Set(results)).sort();
}

function detectRustcVersion() {
  return execFileSync("rustc", ["-vV"], { encoding: "utf8" }).trim();
}

function loadPreviousState(statePath, currentRustc) {
  if (!fs.existsSync(statePath)) return null;
  try {
    const parsed = JSON.parse(fs.readFileSync(statePath, "utf8"));
    if (
      parsed?.schemaVersion !== 1 ||
      typeof parsed.rustc !== "string" ||
      parsed.rustc !== currentRustc ||
      typeof parsed.files !== "object" ||
      parsed.files === null
    ) {
      return null;
    }
    return parsed;
  } catch {
    return null;
  }
}

export function prepareCargoSourceMtimes({
  statePath,
  pendingPath,
  inputs,
  rustc = detectRustcVersion(),
  nowMs = Date.now(),
}) {
  if (!statePath || !pendingPath) {
    throw new Error("--state and --pending are required");
  }
  if (!inputs.length) {
    throw new Error("At least one source input path is required");
  }

  const previous = loadPreviousState(statePath, rustc);
  const previousMaxSec = Number.isFinite(previous?.maxMtimeSec)
    ? Math.floor(previous.maxMtimeSec)
    : 0;
  // Round to whole seconds and advance past any recorded mtime so ext4/overlayfs
  // second-granularity timestamps never compare equal or older than cached rlibs.
  const freshSec = Math.max(Math.ceil(nowMs / 1000), previousMaxSec + 2);

  const files = collectFiles(inputs);
  const nextFiles = {};
  let preserved = 0;
  let refreshed = 0;

  for (const absPath of files) {
    const hash = sha256File(absPath);
    const prevEntry = previous?.files?.[absPath];
    let targetSec = freshSec;
    if (
      prevEntry &&
      prevEntry.sha256 === hash &&
      Number.isInteger(prevEntry.mtimeSec) &&
      prevEntry.mtimeSec > 0
    ) {
      targetSec = prevEntry.mtimeSec;
      preserved += 1;
    } else {
      refreshed += 1;
    }
    fs.utimesSync(absPath, targetSec, targetSec);
    nextFiles[absPath] = { sha256: hash, mtimeSec: targetSec };
  }

  const maxMtimeSec = Object.values(nextFiles).reduce(
    (max, entry) => Math.max(max, entry.mtimeSec),
    freshSec,
  );
  fs.mkdirSync(path.dirname(pendingPath), { recursive: true });
  fs.writeFileSync(
    pendingPath,
    JSON.stringify(
      {
        schemaVersion: 1,
        rustc,
        maxMtimeSec,
        files: nextFiles,
      },
      null,
      2,
    ) + "\n",
  );

  return {
    cacheHit: previous !== null,
    preserved,
    refreshed,
    total: files.length,
    maxMtimeSec,
  };
}

function main(argv) {
  const [command, ...rest] = argv;
  if (command !== "prepare") {
    throw new Error(
      "Usage: sync-cargo-source-mtimes.mjs prepare --state <file> --pending <file> [--rustc <id>] <paths...>",
    );
  }
  let statePath = "";
  let pendingPath = "";
  let rustc;
  const inputs = [];
  for (let i = 0; i < rest.length; i += 1) {
    const arg = rest[i];
    if (arg === "--state") {
      statePath = rest[++i] ?? "";
    } else if (arg === "--pending") {
      pendingPath = rest[++i] ?? "";
    } else if (arg === "--rustc") {
      rustc = rest[++i] ?? "";
    } else if (arg.startsWith("--")) {
      throw new Error(`Unknown option: ${arg}`);
    } else {
      inputs.push(arg);
    }
  }
  const summary = prepareCargoSourceMtimes({
    statePath,
    pendingPath,
    inputs,
    ...(rustc !== undefined ? { rustc } : {}),
  });
  console.log(
    `Cargo source mtimes synced (${summary.cacheHit ? "warm" : "cold"} cache): ${summary.preserved} preserved, ${summary.refreshed} refreshed (${summary.total} files)`,
  );
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
