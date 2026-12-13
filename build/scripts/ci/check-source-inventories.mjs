// SPDX-License-Identifier: AGPL-3.0-or-later
import { execFileSync } from "node:child_process";
import { validateProvenance } from "./verify-client-source-provenance.mjs";
import { verifyVirgultumProvenance } from "./verify-virgultum-source-provenance.mjs";

function git(args, input) {
  return execFileSync("git", ["--no-replace-objects", ...args], {
    input,
    maxBuffer: 256 * 1024 * 1024,
  });
}
function records(args) {
  return git(args).toString().split("\0").slice(0, -1);
}

// Read the candidate index, including GIT_INDEX_FILE for a push or merge.
// Paths never pass through the working tree or enter the batch protocol.
export function indexSnapshot(base) {
  const changes = records([
    "diff",
    "--cached",
    "--no-renames",
    "--no-ext-diff",
    "--raw",
    "--no-abbrev",
    "-z",
    ...base,
    "--",
  ]);
  const before = new Map();
  for (let i = 0; i < changes.length; i += 2) {
    before.set(changes[i + 1], changes[i].split(" ")[2]);
  }
  const ids = new Map();
  for (const row of records(["ls-files", "--stage", "-z"])) {
    const tab = row.indexOf("\t");
    const file = row.slice(tab + 1);
    const [mode, id, stage] = row.slice(0, tab).split(" ");
    if (stage !== "0") throw new Error(`Unresolved merge: ${file}`);
    if (!/^100(644|755)$/.test(mode)) {
      if (/^(client|virgultum)\//.test(file))
        throw new Error(`Expected regular source file: ${file}`);
      continue;
    }
    ids.set(file, id);
  }
  const cache = new Map();
  function load(objects) {
    const missing = [...new Set(objects)].filter((id) => !cache.has(id));
    if (!missing.length) return;
    const bytes = git(["cat-file", "--batch"], missing.join("\n") + "\n");
    let offset = 0;
    for (const id of missing) {
      const end = bytes.indexOf(10, offset);
      const [oid, type, len] = bytes.toString("ascii", offset, end).split(" ");
      const size = Number(len);
      if (
        oid !== id ||
        type !== "blob" ||
        !Number.isSafeInteger(size) ||
        bytes[end + 1 + size] !== 10
      )
        throw new Error(`Cannot read source blob ${id}`);
      cache.set(id, bytes.subarray(end + 1, end + 1 + size));
      offset = end + size + 2;
    }
  }
  function lookup(path) {
    if (!ids.has(path)) throw new Error(`Missing staged file: ${path}`);
    return ids.get(path);
  }
  function read(path) {
    const id = lookup(path);
    load([id]);
    return cache.get(id);
  }
  return {
    files: new Set(ids.keys()),
    changed: new Set(before.keys()),
    preload(paths) {
      load(paths.map(lookup));
    },
    read,
    previous(path) {
      if (!before.has(path)) return read(path);
      const id = before.get(path);
      if (/^0+$/.test(id)) return null;
      load([id]);
      return cache.get(id);
    },
  };
}

function check() {
  const args = process.argv.slice(2);
  let base;
  if (args.length === 1 && args[0] === "--staged") base = [];
  else if (
    args.length === 2 &&
    args[0] === "--base" &&
    /^[a-f0-9]{40}$/.test(args[1])
  )
    base = [args[1]];
  else
    throw new Error(
      "Usage: node build/scripts/ci/check-source-inventories.mjs --staged | --base <full-commit-id>",
    );
  const index = indexSnapshot(base);
  index.preload(
    [...index.files].filter(
      (path) =>
        path === "client/REUSE.toml" ||
        /^(client|virgultum)\/provenance\//.test(path),
    ),
  );
  const findings = validateProvenance(process.cwd(), index);
  try {
    verifyVirgultumProvenance(process.cwd(), { index });
  } catch (error) {
    findings.push(error.message);
  }
  if (findings.length) {
    for (const finding of findings) console.error("- " + finding);
    throw new Error(
      "Review origin, license and existing notices. After staging reviewed source, run node build/scripts/release/refresh-source-inventories.mjs, review and stage the inventory changes, then retry.",
    );
  }
  console.log(
    "Client and Virgultum source inventories match the candidate index.",
  );
}

if (import.meta.main) {
  try {
    check();
  } catch (error) {
    console.error("Source inventory check failed:", error.message);
    process.exitCode = 1;
  }
}
