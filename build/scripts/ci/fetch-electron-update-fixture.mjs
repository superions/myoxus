// SPDX-License-Identifier: AGPL-3.0-or-later
import { appendFile, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { api, base, downloadArtifact } from "./electron-artifact.mjs";

const [run, revision, artifactName, prefix] = process.argv.slice(2);
if (!/^\d+$/.test(run ?? "") || !/^[a-f0-9]{40}$/.test(revision ?? ""))
  throw new Error("Exact fixture run/source required");
// Test-driver corrections may replay original bytes. Product/native inputs may
// not silently change, and the retained package source stays in its evidence.
const source = await api(`${base}/actions/runs/${run}`);
if (
  source.commit_sha !== revision ||
  source.workflow_id !== "electron-packaging.yml"
)
  throw new Error("Fixture source run differs");
execFileSync(
  "git",
  [
    "diff",
    "--exit-code",
    revision,
    "HEAD",
    "--",
    "package.json",
    "yarn.lock",
    ".yarnrc.yml",
    ".yarn",
    "client/apps/electron",
    "client/apps/electron-renderer",
    "client/libs",
    "virgultum",
    "tools",
    "client/branding",
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo",
  ],
  { stdio: "inherit" },
);
const jobs = await api(`${base}/actions/runs/${run}/jobs`);
if (
  !jobs.some(
    (job) =>
      job.name === "Electron source and dependency contracts" &&
      job.status === "success",
  )
)
  throw new Error("Original source/native-unit contracts did not pass");
const identity = artifactName?.match(
  /^electron-update-(native|macos-homebrew|linux-flatpak|windows-(?:nsis|zip))-(stable|beta|internal)$/,
);
const regularWindows = artifactName === "electron-packaging-windows-x64";
if (!prefix || (!identity && !regularWindows))
  throw new Error("Unsupported Electron artifact");
if (regularWindows) {
  const owners = jobs.filter(
    (job) => job.name === "Windows x64 application, ZIP and NSIS",
  );
  if (owners.length !== 1)
    throw new Error("Windows package owner missing or ambiguous");
  const detail = await api(`${base}/actions/jobs/${owners[0].id}`);
  if (
    !detail.steps.some(
      (step) =>
        step.name === "Build and verify application, ZIP and NSIS" &&
        step.status === "success",
    )
  )
    throw new Error("Original package build was not accepted");
} else {
  const [, format, channel] = identity;
  const owner = {
    native: `Build Linux native ${channel} N/N+1 fixtures`,
    "windows-nsis": `Windows nsis ${channel} N/N+1`,
    "windows-zip": `Windows zip ${channel} N/N+1`,
    "linux-flatpak": `Linux flatpak ${channel} N/N+1`,
    "macos-homebrew": `macOS x64 Homebrew ${channel} N/N+1`,
  }[format];
  if (
    !jobs.some(
      (job) =>
        job.name === owner && (format !== "native" || job.status === "success"),
    )
  )
    throw new Error(`Fixture owner missing or unverified: ${owner}`);
}
const root = await mkdtemp(`${prefix}-`);
try {
  const { destination, id } = await downloadArtifact(run, artifactName, root);
  let evidenceRoot = destination;
  if (identity?.[1] === "native") {
    const manifests = [];
    const pending = [destination];
    while (pending.length) {
      const directory = pending.pop();
      for (const entry of await readdir(directory, { withFileTypes: true })) {
        const file = path.join(directory, entry.name);
        if (entry.isDirectory()) pending.push(file);
        else if (entry.name === "fixture-build.json") manifests.push(file);
      }
    }
    if (manifests.length !== 1)
      throw new Error("Expected one native fixture manifest");
    evidenceRoot = path.dirname(manifests[0]);
  }
  await writeFile(
    path.join(evidenceRoot, "fixture-source.json"),
    JSON.stringify({ revision, run, artifact: id }),
  );
  if (process.platform === "win32") process.stdout.write(root + "\n");
  else
    await appendFile(
      process.env.GITHUB_ENV,
      `MYOXUS_UPDATE_E2E_REUSE_DIR=${evidenceRoot}\nMYOXUS_UPDATE_E2E_DOWNLOAD_ROOT=${root}\n`,
    );
  console.error(
    `Reusing ${artifactName}: source ${revision}, run ${run}, artifact ${id}`,
  );
} catch (error) {
  await rm(root, { force: true, recursive: true });
  throw error;
}
