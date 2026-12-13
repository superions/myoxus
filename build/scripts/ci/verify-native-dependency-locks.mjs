#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { loadSourceTool } from "./source-tools.mjs";

const app = "client/apps/ios/App";
const podfile = `${app}/Podfile`;
const lockfile = `${podfile}.lock`;
const project = `${app}/App.xcodeproj/project.pbxproj`;
const gradleLocks = [
  "client/apps/android/App/app/gradle.lockfile",
  "client/apps/android/App/service/gradle.lockfile",
  "client/apps/android/App/capacitor-cordova-android-plugins/gradle.lockfile",
  "client/apps/android/App/settings-gradle.lockfile",
];
const inputs = [
  "yarn.lock",
  "client/apps/ios/package.json",
  "client/apps/android/package.json",
  podfile,
  lockfile,
  ...gradleLocks,
];
const [mode, base] = process.argv.slice(2);
const staged = mode === "--staged";
const indexed = staged || mode === "--check-index";
const git = (...args) =>
  execFileSync("git", args, {
    encoding: "utf8",
    timeout: 5000,
    maxBuffer: 8 * 1024 * 1024,
  });
function read(file) {
  if (indexed) return git("show", `:${file}`);
  if (!lstatSync(file).isFile())
    throw new Error(`Expected a regular file at ${file}`);
  return readFileSync(file, "utf8");
}

// The Podfile uses local Yarn packages. Resolve the exact workspace descriptor,
// including lock-only patch upgrades that leave the declared range unchanged.
function nativeVersions(parse) {
  const yarn = parse(read("yarn.lock"));
  const descriptors = new Map();
  for (const [keys, entry] of Object.entries(yarn))
    for (const key of keys.split(", ")) descriptors.set(key, entry);
  const manifests = {
    ios: JSON.parse(read("client/apps/ios/package.json")),
    android: JSON.parse(read("client/apps/android/package.json")),
  };
  function version(platform, name, section = "dependencies") {
    const path = `client/apps/${platform}`;
    const manifest = manifests[platform];
    const workspace = descriptors.get(`@myoxus/${platform}@workspace:${path}`);
    const range = manifest[section]?.[name];
    const spec = `npm:${range}`;
    const entry = descriptors.get(`${name}@${spec}`);
    if (
      !range ||
      workspace?.dependencies?.[name] !== spec ||
      !entry?.version ||
      entry.resolution !== `${name}@npm:${entry.version}`
    )
      throw new Error(
        `${path} and yarn.lock disagree for ${name}. Run yarn install.`,
      );
    return entry.version;
  }
  for (const platform of ["ios", "android"]) {
    const line = version(platform, `@capacitor/${platform}`);
    if (
      version(platform, "@capacitor/core") !== line ||
      version(platform, "@capacitor/cli", "devDependencies") !== line
    )
      throw new Error(
        `${platform}: align Capacitor core and CLI with ${line} in yarn.lock`,
      );
  }
  const pods = new Map();
  for (const line of read(podfile).split("\n")) {
    if (!/^\s*pod\s/.test(line)) continue;
    const matched =
      /^\s*pod '(\w+)', :path => '(\.\.\/\.\.\/\.\.\/\.\.\/node_modules\/([@\w-]+(?:\/[\w-]+)?))'\s*$/.exec(
        line,
      );
    if (!matched || pods.has(matched[1]))
      throw new Error("Review new Podfile dependency or duplicate pod.");
    const [, name, path, pkg] = matched;
    pods.set(name, { path, pkg, version: version("ios", pkg) });
  }
  const required = {
    Capacitor: "@capacitor/ios",
    CapacitorCordova: "@capacitor/ios",
    CapacitorApp: "@capacitor/app",
    CapacitorBrowser: "@capacitor/browser",
    CapacitorKeyboard: "@capacitor/keyboard",
    CapacitorHaptics: "@capacitor/haptics",
    CapacitorPluginAppTrackingTransparency:
      "capacitor-plugin-app-tracking-transparency",
  };
  for (const [name, pkg] of Object.entries(required))
    if (pods.get(name)?.pkg !== pkg)
      throw new Error(`Podfile must resolve ${name} through ${pkg}`);
  return pods;
}

function podVersions(lock) {
  const pods = new Map();
  for (const entry of lock.PODS ?? []) {
    const key = typeof entry === "string" ? entry : Object.keys(entry)[0];
    const match = /^(\w+) \(([^)]+)\)$/.exec(key);
    if (!match || pods.has(match[1]))
      throw new Error("Invalid or duplicate CocoaPods resolution");
    pods.set(match[1], match[2]);
  }
  return pods;
}

function issues(expected, lock, previous) {
  const findings = [];
  const versions = podVersions(lock);
  const old = previous && podVersions(previous);
  if (
    versions.size !== expected.size ||
    !Array.isArray(lock.DEPENDENCIES) ||
    lock.DEPENDENCIES.length !== expected.size ||
    Object.keys(lock["EXTERNAL SOURCES"] ?? {}).length !== expected.size ||
    Object.keys(lock["SPEC CHECKSUMS"] ?? {}).length !== expected.size
  )
    findings.push("CocoaPods inventory differs from Podfile");
  if (
    lock["PODFILE CHECKSUM"] !==
    createHash("sha1").update(read(podfile)).digest("hex")
  )
    findings.push("Podfile checksum changed");
  for (const [name, { version, path }] of expected) {
    if (versions.get(name) !== version)
      findings.push(
        `${name} must be locked to ${version}, found ${versions.get(name)}`,
      );
    if (
      lock["EXTERNAL SOURCES"]?.[name]?.[":path"] !== path ||
      !lock.DEPENDENCIES?.includes(`${name} (from \`${path}\`)`)
    )
      findings.push(`${name} source differs from Podfile`);
    // Each normalized podspec contains its version. A version-only edit
    // retaining the previous checksum cannot be a CocoaPods-generated lock.
    const checksum = lock["SPEC CHECKSUMS"]?.[name];
    if (
      !/^[0-9a-f]{40}$/.test(checksum) ||
      (old?.has(name) &&
        old.get(name) !== version &&
        previous["SPEC CHECKSUMS"]?.[name] === checksum)
    )
      findings.push(`${name} requires a regenerated spec checksum`);
  }
  return findings;
}

// Only trusted local writes reach CocoaPods. Its Ruby hooks and project
// integration run on a disposable copy, leaving the developer's Pods alone.
function generate(expected) {
  for (const { pkg, version } of expected.values()) {
    const file = `node_modules/${pkg}/package.json`;
    if (JSON.parse(readFileSync(file, "utf8")).version !== version)
      throw new Error(
        `Install the locked ${pkg}@${version} with yarn install --immutable first.`,
      );
  }
  const tmp = mkdtempSync(join(tmpdir(), "myoxus-pods-"));
  try {
    mkdirSync(dirname(join(tmp, project)), { recursive: true });
    for (const file of [project, podfile])
      writeFileSync(join(tmp, file), read(file));
    symlinkSync(resolve("node_modules"), join(tmp, "node_modules"), "dir");
    execFileSync("pod", ["install", "--no-repo-update", "--silent"], {
      cwd: join(tmp, app),
      stdio: "inherit",
      timeout: 120000,
      env: { ...process.env, COCOAPODS_DISABLE_STATS: "true" },
    });
    return readFileSync(join(tmp, lockfile), "utf8");
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

function main() {
  if (
    (mode && !["--check-index", "--staged", "--write"].includes(mode)) ||
    (base && (mode !== "--check-index" || !/^[0-9a-f]{40,64}$/.test(base))) ||
    process.argv.length > 4
  )
    throw new Error(
      "Expected --check-index [base], --staged, --write or no arguments",
    );
  const changed = staged
    ? git(
        "diff",
        "--cached",
        "--name-only",
        "--no-renames",
        "-z",
        "--",
        ...inputs,
      )
        .split("\0")
        .filter(Boolean)
    : [];
  if (staged && !changed.length) return;
  if (indexed) {
    const entries = git("ls-files", "--stage", "-z", "--", ...inputs)
      .split("\0")
      .filter(Boolean);
    if (
      entries.length !== inputs.length ||
      entries.some((line) => !/^100(?:644|755) [a-f0-9]+ 0\t/.test(line))
    )
      throw new Error(
        "Native dependency inputs must be regular files in the candidate index.",
      );
  }
  const { parse } = loadSourceTool("yaml");
  for (const path of gradleLocks)
    if (!read(path).trim())
      throw new Error(`missing generated Android dependency lock: ${path}`);
  const expected = nativeVersions(parse);
  const reference = staged && changed.includes(lockfile) ? "HEAD" : base;
  const previous = reference && parse(git("show", `${reference}:${lockfile}`));
  const before = read(lockfile);
  let findings = issues(expected, parse(before), previous);
  if (
    mode === "--write" ||
    (staged &&
      findings.length &&
      (changed.includes("yarn.lock") || changed.includes(podfile)) &&
      !changed.includes(lockfile))
  ) {
    const untouched = () =>
      lstatSync(lockfile).isFile() &&
      readFileSync(lockfile, "utf8") === before &&
      (!staged || read(lockfile) === before);
    if (!untouched())
      throw new Error("Preserving unstaged changes to Podfile.lock.");
    const generated = generate(expected);
    findings = issues(expected, parse(generated), previous);
    if (!findings.length && before !== generated) {
      if (!untouched())
        throw new Error("Podfile.lock changed during CocoaPods installation.");
      const temp = mkdtempSync(join(app, ".lock-"));
      try {
        writeFileSync(join(temp, "lock"), generated);
        renameSync(join(temp, "lock"), lockfile);
        if (staged) git("add", "--", lockfile);
      } finally {
        rmSync(temp, { recursive: true, force: true });
      }
    }
  }
  if (findings.length) throw new Error(findings.join("\n"));
  console.log(
    `Native dependency locks aligned (Capacitor ${expected.get("Capacitor").version}).`,
  );
}

try {
  main();
} catch (error) {
  console.error("native-dependency-locks:", error.message);
  console.error(
    "For trusted iOS updates install CocoaPods, run yarn install --immutable and node build/scripts/ci/verify-native-dependency-locks.mjs --write.",
  );
  process.exitCode = 1;
}
