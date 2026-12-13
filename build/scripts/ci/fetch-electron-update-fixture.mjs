// SPDX-License-Identifier: AGPL-3.0-or-later
import { createWriteStream } from "node:fs";
import { appendFile, mkdtemp, readdir, rm, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import path from "node:path";

const [run, revision, artifactName, prefix] = process.argv.slice(2);
if (!/^\d+$/.test(run ?? "") || !/^[a-f0-9]{40}$/.test(revision ?? ""))
  throw new Error("Exact fixture run/source required");
const origin = "https://git.blume29.de";
const base = `${origin}/api/v1/repos/myoxus/myoxus`;
const token = process.env.ARTIFACT_TOKEN;
if (!token) throw new Error("ARTIFACT_TOKEN is required");
const headers = { Authorization: `token ${token}` };
delete process.env.ARTIFACT_TOKEN;
async function api(url) {
  const response = await fetch(url, {
    headers,
    redirect: "error",
    signal: AbortSignal.timeout(30000),
  });
  if (!response.ok) throw new Error(`Fixture API ${response.status}`);
  return response.json();
}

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
const artifacts = await api(`${base}/actions/runs/${run}/artifacts`);
const matching = artifacts.filter(
  (artifact) => artifact.name === artifactName && !artifact.expired,
);
if (matching.length !== 1)
  throw new Error("Expected one retained channel fixture");
const url = new URL(matching[0].archive_download_url);
const { id, size_in_bytes: expectedSize } = matching[0];
if (
  !Number.isSafeInteger(id) ||
  id < 1 ||
  url.href !== `${base}/actions/artifacts/${id}/zip` ||
  !Number.isSafeInteger(expectedSize) ||
  expectedSize <= 0
)
  throw new Error("Non-canonical fixture archive");
let response = await fetch(url, {
  headers,
  redirect: "manual",
  signal: AbortSignal.timeout(600000),
});
if ([301, 302, 303, 307, 308].includes(response.status)) {
  const location = response.headers.get("location");
  if (!location) throw new Error("Fixture redirect has no target");
  const target = new URL(location, url);
  if (target.protocol !== "https:" || target.username || target.password)
    throw new Error("Unsafe fixture redirect");
  // Object-storage redirects must never receive the repository credential.
  response = await fetch(target, {
    redirect: "error",
    signal: AbortSignal.timeout(600000),
  });
}
if (!response.ok) throw new Error(`Fixture download ${response.status}`);
const root = await mkdtemp(`${prefix}-`);
const archive = path.join(root, "fixture.zip");
const destination = path.join(root, "payload");
try {
  await pipeline(
    Readable.fromWeb(response.body),
    async function* (source) {
      let size = 0;
      for await (const chunk of source) {
        size += chunk.length;
        if (size > expectedSize) throw new Error("Oversized fixture archive");
        yield chunk;
      }
      if (size !== expectedSize) throw new Error("Truncated fixture archive");
    },
    createWriteStream(archive, { flags: "wx" }),
  );
  execFileSync(
    process.platform === "win32"
      ? "powershell"
      : process.platform === "darwin"
        ? "ditto"
        : "unzip",
    process.platform === "win32"
      ? [
          "-NoProfile",
          "-NonInteractive",
          "-Command",
          "$ErrorActionPreference='Stop'; Expand-Archive -LiteralPath $env:MYOXUS_FIXTURE_ARCHIVE -DestinationPath $env:MYOXUS_FIXTURE_DESTINATION -Force",
        ]
      : process.platform === "darwin"
        ? ["-x", "-k", archive, destination]
        : ["-q", archive, "-d", destination],
    {
      stdio: "inherit",
      timeout: 600_000,
      env: {
        ...process.env,
        MYOXUS_FIXTURE_ARCHIVE: archive,
        MYOXUS_FIXTURE_DESTINATION: destination,
      },
    },
  );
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
    JSON.stringify({ revision, run, artifact: matching[0].id }),
  );
  if (process.platform === "win32") process.stdout.write(root + "\n");
  else
    await appendFile(
      process.env.GITHUB_ENV,
      `MYOXUS_UPDATE_E2E_REUSE_DIR=${evidenceRoot}\nMYOXUS_UPDATE_E2E_DOWNLOAD_ROOT=${root}\n`,
    );
  console.error(
    `Reusing ${artifactName}: source ${revision}, run ${run}, artifact ${matching[0].id}`,
  );
} catch (error) {
  await rm(root, { force: true, recursive: true });
  throw error;
} finally {
  await rm(archive, { force: true });
}
