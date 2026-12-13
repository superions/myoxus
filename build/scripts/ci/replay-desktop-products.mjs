// SPDX-License-Identifier: AGPL-3.0-or-later
// Read-only exercise of a complete retained package set. Never promote this
// evidence to a different source revision or a signed release.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  linkSync,
  mkdirSync,
  mkdtempDisposableSync,
  readdirSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import path from "node:path";
import { api, base, downloadArtifact } from "./electron-artifact.mjs";

const {
  PRODUCT_RUN: run,
  PACKAGE_REVISION: revision,
  MYOXUS_RELEASE_VERSION: version,
} = process.env;
const mode = process.argv[2];
assert.match(run ?? "", /^[1-9]\d*$/);
const runUrl = base + "/actions/runs/" + run;
const source = await api(runUrl);
assert.equal(source.workflow_id, "electron-packaging.yml");
assert.equal(source.status, "success");
assert.match(source.commit_sha, /^[a-f0-9]{40}$/);
const owners = {
  "linux-x64": "Linux x64 application, DEB, RPM and Flatpak",
  "macos-x64": "macOS x64 application, DMG and ZIP",
  "macos-arm64": "macOS arm64 application, DMG and ZIP",
  "windows-x64": "Windows x64 application, ZIP and NSIS",
};
if (mode === "inspect") {
  const jobs = await api(runUrl + "/jobs");
  for (const name of [
    "Electron source and dependency contracts",
    ...Object.values(owners),
  ])
    assert.equal(
      jobs.filter((j) => j.name === name && j.status === "success").length,
      1,
      name,
    );
  execFileSync("git", [
    "merge-base",
    "--is-ancestor",
    source.commit_sha,
    "HEAD",
  ]);
  const manifest = JSON.parse(
    execFileSync(
      "git",
      ["show", source.commit_sha + ":client/apps/electron/package.json"],
      { encoding: "utf8" },
    ),
  );
  assert.match(manifest.version, /^\d+\.\d+\.\d+$/);
  appendFileSync(
    process.env.GITHUB_OUTPUT,
    `revision=${source.commit_sha}\nversion=${manifest.version}\n`,
  );
  console.log(
    "Testing retained packages from",
    source.commit_sha,
    "against stack",
    process.env.GITHUB_SHA,
  );
} else {
  assert.equal(revision, source.commit_sha);
  assert.match(version ?? "", /^\d+\.\d+\.\d+$/);
  assert.ok(["aggregate", "linux", "macos", "windows"].includes(mode));
  const evidence = [];
  mkdirSync("dist", { recursive: true });
  for (const owner of Object.keys(owners)) {
    const [platform, arch] = owner.split("-");
    if (mode !== "aggregate" && mode !== platform) continue;
    using tmp = mkdtempDisposableSync("dist/product-");
    const { destination, id } = await downloadArtifact(
      run,
      "electron-packaging-" + owner,
      tmp.path,
    );
    console.log("Received", owner, "artifact", id);
    const linux = platform === "linux";
    if (linux)
      execFileSync(
        "bash",
        ["build/scripts/ci/verify-sha256sums.sh", destination],
        { stdio: "inherit" },
      );
    const groups = linux
      ? [["deb"], ["rpm"], ["flatpak"]]
      : [platform === "windows" ? ["nsis", "zip"] : ["dmg", "zip"]];
    const root = linux ? path.join(destination, "linux") : destination;
    const files = readdirSync(root, {
      recursive: true,
      withFileTypes: true,
    }).filter((e) => !e.isDirectory());
    assert.ok(files.every((e) => e.isFile()));
    assert.equal(files.length, groups.flat().length);
    for (const formats of groups) {
      const cell = linux ? owner + "-" + formats[0] : owner;
      const folder = path.join("dist/products", cell);
      mkdirSync(path.join(folder, "packages"), { recursive: true });
      if (mode === "aggregate") {
        const target = linux
          ? path.join(folder, "evidence", "runtime")
          : path.join(folder, "evidence");
        mkdirSync(path.dirname(target), { recursive: true });
        renameSync(
          path.join("dist/records", linux ? formats[0] : platform, cell),
          target,
        );
      }
      writeFileSync(
        path.join(folder, "cell.json"),
        JSON.stringify({
          schema: "myoxus.desktop-release-cell.v1",
          version,
          channel: "stable",
          sourceCommit: revision,
          arch,
          platform,
          formats,
        }),
        { flag: "wx" },
      );
      for (const format of formats) {
        const name = `myoxus-${version}-stable-${owner}.${format === "nsis" ? "exe" : format}`;
        const found = files.filter((e) => e.name === name);
        assert.equal(found.length, 1, name);
        linkSync(
          path.join(found[0].parentPath, name),
          path.join(folder, "packages", name),
        );
        const filename =
          arch === "arm64" ? "build-only.json" : "product-flow.json";
        evidence.push(
          path.join(folder, "evidence", linux ? "runtime" : format, filename),
        );
      }
    }
    if (linux && mode === "linux")
      renameSync(destination, "dist/release-linux");
  }
  if (mode === "aggregate")
    execFileSync(
      process.execPath,
      [
        "build/scripts/ci/verify-electron-product-flow-evidence.mjs",
        version,
        ...evidence,
      ],
      { stdio: "inherit" },
    );
}
