import { execFileSync } from "node:child_process";
import { readdirSync, rmdirSync, rmSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

import { exec } from "@myoxus-tools/utils/process";

import { Command, Option } from "./command";

const SWEEP_ROOTS = ["client", "virgultum", "tools", "tests"] as const;
const SKIPPED_DIRS = new Set(["node_modules", ".git"]);
const DIST_AND_TSBUILD_DIRS = new Set(["dist", ".tsbuild"]);
const TSBUILD_ONLY_DIRS = new Set([".tsbuild"]);
// Fallback protection when Git metadata is unavailable (e.g., source tarballs / Docker contexts).
const ALWAYS_PRESERVED_DIRS = new Set(["virgultum/icons/dist"]);
const MAX_SWEEP_DEPTH = 10;

function isProtectedDir(
  rel: string,
  trackedPrefixes: Set<string> | null,
): boolean {
  return ALWAYS_PRESERVED_DIRS.has(rel) || Boolean(trackedPrefixes?.has(rel));
}

/**
 * Returns relative POSIX-style directory prefixes that contain at least one
 * Git-tracked file so cleaning never deletes tracked build assets such as
 * `virgultum/icons/dist/`. Returns `null` when Git metadata is unavailable.
 */
function collectTrackedDirPrefixes(repoRoot: string): Set<string> | null {
  try {
    const raw = execFileSync("git", ["ls-files", "-z"], {
      cwd: repoRoot,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
    const prefixes = new Set<string>();
    for (const file of raw.split("\0")) {
      if (!file) continue;
      let dir = dirname(file);
      while (dir && dir !== "." && !prefixes.has(dir)) {
        prefixes.add(dir);
        dir = dirname(dir);
      }
    }
    return prefixes;
  } catch {
    return null;
  }
}

function toPosixRelative(repoRoot: string, absPath: string): string {
  return relative(repoRoot, absPath).split("\\").join("/");
}

/**
 * Bounded recursive walk collecting untracked `dist/` and `.tsbuild/` output
 * directories under the configured roots, skipping symlinks, `node_modules/`,
 * `.git/`, and any directory containing Git-tracked files.
 */
function findDisposableOutputDirs(
  repoRoot: string,
  trackedPrefixes: Set<string> | null,
  targetNames: ReadonlySet<string>,
): string[] {
  const found: string[] = [];

  const walk = (dir: string, depth: number) => {
    if (depth > MAX_SWEEP_DEPTH) return;
    let entries;
    try {
      entries = readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }

    for (const entry of entries) {
      if (entry.isSymbolicLink() || !entry.isDirectory()) continue;
      if (SKIPPED_DIRS.has(entry.name)) continue;

      const absPath = join(dir, entry.name);
      if (targetNames.has(entry.name)) {
        const rel = toPosixRelative(repoRoot, absPath);
        if (isProtectedDir(rel, trackedPrefixes)) {
          continue;
        }
        found.push(absPath);
        continue;
      }

      walk(absPath, depth + 1);
    }
  };

  for (const root of SWEEP_ROOTS) {
    walk(resolve(repoRoot, root), 0);
  }

  return found.sort();
}

/**
 * Removes empty untracked parent directories left behind after sweeping an
 * orphaned `dist/` from a deleted package, stopping strictly below the sweep
 * root and never touching tracked directories.
 */
function pruneEmptyUntrackedParents(
  removedDir: string,
  repoRoot: string,
  trackedPrefixes: Set<string> | null,
): void {
  if (!trackedPrefixes) return;
  const stopRoots = new Set(SWEEP_ROOTS.map((r) => resolve(repoRoot, r)));
  let current = dirname(removedDir);

  while (current !== repoRoot && !stopRoots.has(current)) {
    const rel = toPosixRelative(repoRoot, current);
    if (trackedPrefixes.has(rel)) break;
    try {
      if (readdirSync(current).length > 0) break;
      rmdirSync(current);
      current = dirname(current);
    } catch {
      break;
    }
  }
}

export class CleanCommand extends Command {
  static override paths = [["clean"]];

  cleanDist = Option.Boolean("--dist", false);
  cleanTsBuild = Option.Boolean("--tsbuild", false);
  cleanRustTarget = Option.Boolean("--rust", false);
  cleanNodeModules = Option.Boolean("--node-modules", false);
  all = Option.Boolean("--all,-a", false);

  async execute() {
    this.logger.info("Cleaning Workspace...");
    // Run `tsc -b --clean` before removing `node_modules/` so TypeScript's
    // own project-reference outputs and `.tsbuildinfo` files clear cleanly.
    if (this.all || this.cleanDist || this.cleanTsBuild) {
      this.doCleanTsBuild();
    }

    if (this.all || this.cleanNodeModules) {
      this.doCleanNodeModules();
    }

    if (this.all || this.cleanDist) {
      this.doCleanDist();
    }

    if (this.all || this.cleanRustTarget) {
      this.doCleanRust();
    }
  }

  doCleanNodeModules() {
    this.logger.info("Cleaning node_modules...");

    const rootNodeModules = this.workspace.join("node_modules");
    if (rootNodeModules.isDirectory()) {
      this.logger.info(`Cleaning ${rootNodeModules}`);
      rmSync(rootNodeModules.value, { recursive: true });
    }

    this.workspace.forEach((pkg) => {
      const nodeModules = pkg.nodeModulesPath;
      if (nodeModules.isDirectory()) {
        this.logger.info(`Cleaning ${nodeModules}`);
        rmSync(nodeModules.value, { recursive: true });
      }
    });

    this.logger.info("node_modules cleaned");
  }

  doCleanTsBuild() {
    this.logger.info("Cleaning TypeScript build outputs (tsc -b --clean)...");
    try {
      exec("tsc", "yarn tsc -b --clean");
    } catch (error) {
      this.logger.info(
        `Skipping tsc -b --clean (${error instanceof Error ? error.message : String(error)})`,
      );
    }

    const repoRoot = this.workspace.path.value;
    const trackedPrefixes = collectTrackedDirPrefixes(repoRoot);
    for (const dir of findDisposableOutputDirs(
      repoRoot,
      trackedPrefixes,
      TSBUILD_ONLY_DIRS,
    )) {
      this.logger.info(`Cleaning ${dir}`);
      rmSync(dir, { recursive: true, force: true });
      pruneEmptyUntrackedParents(dir, repoRoot, trackedPrefixes);
    }
  }

  doCleanDist() {
    this.logger.info("Cleaning dist...");

    const repoRoot = this.workspace.path.value;
    const trackedPrefixes = collectTrackedDirPrefixes(repoRoot);
    const cleaned = new Set<string>();

    const removeIfUntracked = (absPath: string) => {
      const resolved = resolve(absPath);
      if (cleaned.has(resolved)) return;
      const rel = toPosixRelative(repoRoot, resolved);
      if (isProtectedDir(rel, trackedPrefixes)) {
        this.logger.info(`Preserving tracked directory ${rel}`);
        return;
      }
      this.logger.info(`Cleaning ${resolved}`);
      rmSync(resolved, { recursive: true, force: true });
      cleaned.add(resolved);
    };

    this.workspace.forEach((pkg) => {
      if (pkg.distPath.isDirectory()) {
        removeIfUntracked(pkg.distPath.value);
      }

      if (pkg.libPath.isDirectory()) {
        removeIfUntracked(pkg.libPath.value);
      }
    });

    // Sweep orphaned `dist/` and `.tsbuild/` outputs outside active workspaces
    // (for example deleted or consolidated legacy packages).
    for (const dir of findDisposableOutputDirs(
      repoRoot,
      trackedPrefixes,
      DIST_AND_TSBUILD_DIRS,
    )) {
      removeIfUntracked(dir);
      pruneEmptyUntrackedParents(dir, repoRoot, trackedPrefixes);
    }

    this.logger.info("dist cleaned");
  }

  doCleanRust() {
    exec("", "cargo clean");
  }
}
