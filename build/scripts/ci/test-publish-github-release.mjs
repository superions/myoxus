// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { writeReleaseMetadata } from "./write-desktop-release-metadata.mjs";
import {
  backfillGithubContainers,
  dispatchContainerCopy,
  nativeServerPackageVersion,
  prepareRelease,
  publishPreparedRelease,
} from "../release/publish-github-release.mjs";
import {
  assertReleaseVersion,
  githubContainers,
} from "../release/github-container-registry.mjs";

const revision = "1".repeat(40),
  commit = "2".repeat(40),
  version = "1.2.3";
const repository = "https://github.com/superions/myoxus";
const token = "fixture-github-contents-token";
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
const response = (value, status = 200) =>
  new Response(Buffer.isBuffer(value) ? value : JSON.stringify(value), {
    status,
  });

function fixture(t, options = {}) {
  const relVersion = options.version ?? version;
  const relPrerelease = options.prerelease ?? relVersion.includes("-");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "myoxus-github-copy-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const publicSource = {
    repository,
    commit,
    tree: "3".repeat(40),
  };
  const input = {
    scope: "selfhost",
    tag: `v${relVersion}`,
    version: relVersion,
    prerelease: relPrerelease,
    notes: "Self-hosting release. Desktop packages are not included.",
    assets: [],
    containers: [],
  };
  const bodies = new Map();
  function asset(name, kind, value, role) {
    const bytes = Buffer.from(
      typeof value === "string" || Buffer.isBuffer(value)
        ? value
        : JSON.stringify(value),
    );
    const url = `https://git.blume29.de/api/packages/myoxus/generic/reviewed/${relVersion}/${name}`;
    bodies.set(url, bytes);
    input.assets.push({
      name,
      kind,
      url,
      sha256: digest(bytes),
      size: bytes.length,
      ...(role ? { role } : {}),
    });
  }
  const provenance = {
    schemaVersion: 1,
    revision,
    publicSource,
    summary: { inReleaseBlocked: [], inReleaseReady: ["server", "frontends"] },
  };
  asset("release-provenance.json", "provenance", provenance);
  asset("server-legal.tar", "legal", "owned legal bundle bytes");
  asset("server.cdx.json", "sbom", {
    bomFormat: "CycloneDX",
    specVersion: "1.5",
    metadata: { component: { name: "myoxus-server", version: relVersion } },
  });
  input.containers = [
    {
      role: "server",
      coordinate: `git.blume29.de/myoxus/myoxus@sha256:${"a".repeat(64)}`,
    },
    {
      role: "web",
      coordinate: `git.blume29.de/myoxus/myoxus-web-frontend@sha256:${"b".repeat(64)}`,
    },
    {
      role: "admin",
      coordinate: `git.blume29.de/myoxus/myoxus-admin-frontend@sha256:${"c".repeat(64)}`,
    },
  ];
  const inputFile = path.join(root, "allowlist.json");
  const save = () => fs.writeFileSync(inputFile, JSON.stringify(input));
  save();
  const state = {
    release: undefined,
    assets: [],
    writes: [],
    failNextUpload: false,
    tagCommit: undefined,
    sourcePublished: true,
    nextAssetId: 1,
    tree: publicSource.tree,
    expectedAssets: 2,
    cask: undefined,
  };
  const fetchImpl = async (url, options = {}) => {
    const u = new URL(url),
      method = options.method ?? "GET";
    if (method !== "GET") state.writes.push(`${method} ${u.pathname}`);
    if (bodies.has(url)) return response(bodies.get(url));
    if (
      u.hostname === "github.com" &&
      u.pathname.includes("/releases/download/")
    ) {
      assert.equal(
        options.headers?.Authorization,
        undefined,
        "Public readback must be anonymous",
      );
      assert.equal(state.release.draft, false);
      const item = state.assets.find(
        (a) => a.name === decodeURIComponent(u.pathname.split("/").at(-1)),
      );
      return response(item?.bytes ?? Buffer.alloc(0), item ? 200 : 404);
    }
    if (u.pathname.endsWith("/contents/Casks/myoxus.rb")) {
      if (method === "GET")
        return state.cask ? response(state.cask) : response({}, 404);
      assert.equal(
        state.release.draft,
        false,
        "Cask must never advertise an incomplete release",
      );
      const body = JSON.parse(options.body);
      assert.equal(body.sha, state.cask?.sha);
      state.cask = { sha: "fixture-content-sha", content: body.content };
      return response(state.cask);
    }
    if (u.pathname.endsWith(`/git/commits/${commit}`))
      return state.sourcePublished
        ? response({ sha: commit, tree: { sha: state.tree } })
        : response({}, 404);
    if (u.pathname.includes("/git/ref/tags/"))
      return state.tagCommit
        ? response({ object: { type: "commit", sha: state.tagCommit } })
        : response({}, 404);
    if (u.pathname.endsWith("/releases/latest"))
      return state.latest ? response(state.latest) : response({}, 404);
    if (u.pathname.includes("/releases/tags/"))
      return state.release && !state.release.draft
        ? response(state.release)
        : response({}, 404);
    if (u.hostname === "uploads.github.com") {
      assert.equal(options.headers.Accept, "application/vnd.github+json");
      if (state.failNextUpload) {
        state.failNextUpload = false;
        state.assets.push({
          id: state.nextAssetId++,
          name: u.searchParams.get("name"),
          size: 0,
          state: "starter",
        });
        return response({}, 503);
      }
      assert.equal(options.headers.Authorization, `Bearer ${token}`);
      const bytes = Buffer.from(options.body);
      // Emulate GitHub Releases API asset-name sanitization (special chars like
      // `~` are silently replaced with `.` on upload).
      const uploadedName = u.searchParams
        .get("name")
        .replace(/[^A-Za-z0-9._+-]/g, ".");
      const item = {
        id: state.nextAssetId++,
        name: uploadedName,
        size: bytes.length,
        bytes,
        digest: `sha256:${digest(bytes)}`,
        state: "uploaded",
      };
      state.assets.push(item);
      return response({ id: item.id });
    }
    if (/\/releases\/assets\/\d+$/.test(u.pathname)) {
      const item = state.assets.find(
        (a) => a.id === Number(u.pathname.split("/").at(-1)),
      );
      if (method === "DELETE") {
        assert.equal(state.release.draft, true);
        assert.equal(item.state, "starter");
        state.assets.splice(state.assets.indexOf(item), 1);
        return new Response(null, { status: 204 });
      }
      return response(item.bytes);
    }
    if (/\/releases\/\d+\/assets$/.test(u.pathname))
      return response(state.assets.map(({ bytes: _bytes, ...item }) => item));
    if (u.pathname.endsWith("/releases") && method === "GET")
      return response(state.release ? [state.release] : []);
    if (u.pathname.endsWith("/releases") && method === "POST") {
      assert.equal(
        state.release,
        undefined,
        "retry must recover the existing draft",
      );
      state.release = { ...JSON.parse(options.body), id: 41 };
      return response(state.release, 201);
    }
    if (u.pathname.endsWith("/releases/41") && method === "PATCH") {
      assert.equal(
        state.assets.length,
        state.expectedAssets,
        "an incomplete draft must never be published",
      );
      Object.assign(state.release, JSON.parse(options.body));
      if (state.release.make_latest === "true") state.latest = state.release;
      state.tagCommit = commit;
      return response(state.release);
    }
    throw new Error(`Unexpected fixture request ${method} ${url}`);
  };
  return { root, inputFile, input, bodies, state, fetchImpl, save, asset };
}

test("preparation copies qualified bytes and rejects changed source or desktop payloads", async (t) => {
  const f = fixture(t);
  const nativeServerRoot = path.join(f.root, "server-release");
  const nativeRun = path.join(nativeServerRoot, `42-${revision}`);
  const deb = `packages/deb/myoxus-server_${version}+git.${"4".repeat(12)}_amd64.deb`;
  const rpm = `packages/rpm/myoxus-server-${version}+git.${"4".repeat(12)}-1.x86_64.rpm`;
  const files = [
    [deb, "qualified DEB bytes"],
    [rpm, "qualified RPM bytes"],
    [
      "bundle/myoxus-server-linux-x64/legal/sbom/server.cdx.json",
      JSON.stringify({
        metadata: {
          component: {
            version,
            properties: [
              { name: "myoxus:git-revision", value: "5".repeat(40) },
            ],
          },
        },
      }),
    ],
  ];
  for (const [relative, bytes] of files) {
    fs.mkdirSync(path.dirname(path.join(nativeRun, relative)), {
      recursive: true,
    });
    fs.writeFileSync(path.join(nativeRun, relative), bytes);
  }
  fs.writeFileSync(
    path.join(nativeRun, "SHA256SUMS"),
    files
      .map(([relative, bytes]) => `${digest(bytes)}  ${relative}\n`)
      .join(""),
  );
  f.state.sourcePublished = false;
  const prepared = await prepareRelease({
    inputFile: f.inputFile,
    outputDir: path.join(f.root, "prepared"),
    fetchImpl: f.fetchImpl,
    nativeServerRoot,
  });
  assert.equal(prepared.plan.assets.length, 4);
  assert.deepEqual(
    execFileSync("tar", [
      "-xzOf",
      path.join(
        prepared.output,
        "assets",
        `myoxus-${version}-legal-provenance.tar.gz`,
      ),
      "server-legal.tar",
    ]),
    f.bodies.get(f.input.assets.find((a) => a.kind === "legal").url),
  );
  assert.equal(
    prepared.plan.assets.some((a) => /source.*\.tar$/.test(a.name)),
    false,
  );
  assert.equal(
    fs.readFileSync(
      path.join(prepared.output, "assets", path.basename(deb)),
      "utf8",
    ),
    "qualified DEB bytes",
  );
  fs.writeFileSync(path.join(nativeRun, rpm), "changed RPM bytes");
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "changed-native"),
      fetchImpl: f.fetchImpl,
      nativeServerRoot,
    }),
    /Native server checksum differs/,
  );
  await assert.rejects(
    publishPreparedRelease({
      planFile: path.join(prepared.output, "github-release-plan.json"),
      expectedSha256: prepared.sha256,
      token,
      fetchImpl: f.fetchImpl,
    }),
    /HTTP 404/,
  );
  assert.equal(f.state.writes.length, 0);
  f.state.sourcePublished = true;
  f.state.expectedAssets = prepared.plan.assets.length;
  const options = {
    planFile: path.join(prepared.output, "github-release-plan.json"),
    expectedSha256: prepared.sha256,
    token,
    fetchImpl: f.fetchImpl,
    copyContainers: async () => {},
  };
  f.state.latest = { id: 21, tag_name: "macos-client-v1.2.3" };
  await publishPreparedRelease(options);
  assert.equal(f.state.latest.tag_name, f.input.tag);
  assert.equal(f.state.latest.prerelease, false);
  f.state.latest = { id: 42, tag_name: "v999.20.0" };
  await publishPreparedRelease(options);
  assert.equal(f.state.latest.id, 42);
  f.bodies.set(
    f.input.assets.find((a) => a.kind === "legal").url,
    Buffer.from("different legal bytes"),
  );
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "wrong-source"),
      fetchImpl: f.fetchImpl,
    }),
    /bytes differ/i,
  );
  f.input.assets[0].name = "myoxus-installer.exe";
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "desktop"),
      fetchImpl: f.fetchImpl,
    }),
    /must not contain desktop/,
  );
});

test("desktop copy preserves producer bytes, binds separate public source and publishes a recoverable GitHub Cask", async (t) => {
  const f = fixture(t);
  Object.assign(f.input, {
    scope: "desktop",
    tag: `macos-client-v${version}`,
    prerelease: false,
    containers: [],
    assets: [],
  });
  const releaseDir = path.join(f.root, "desktop");
  fs.mkdirSync(path.join(releaseDir, "macos"), { recursive: true });
  const evidence = {};
  for (const arch of ["arm64", "x64"])
    for (const ext of ["dmg", "zip"]) {
      const name = `myoxus-${version}-stable-macos-${arch}.${ext}`;
      const bytes = Buffer.from(`original producer ${name}`);
      fs.writeFileSync(path.join(releaseDir, "macos", name), bytes);
      evidence[name] = {
        status: "ad-hoc",
        verifier: "codesign",
        sha256: digest(bytes),
      };
      f.asset(name, "desktop-package", bytes);
    }
  const sbom = path.join(releaseDir, "desktop.cdx.json");
  fs.writeFileSync(
    sbom,
    JSON.stringify({
      bomFormat: "CycloneDX",
      specVersion: "1.5",
      metadata: { component: { version } },
      components: [{ name: "electron" }, { name: "mediabunny" }],
    }),
  );
  const signatures = path.join(f.root, "signatures.json");
  fs.writeFileSync(signatures, JSON.stringify(evidence));
  process.env.SOURCE_DATE_EPOCH = "0";
  writeReleaseMetadata({
    releaseDir,
    version,
    channel: "stable",
    scope: "macos",
    sourceCommit: revision,
    sourceRepository: "myoxus/myoxus",
    builderId: "https://git.blume29.de/myoxus/myoxus/actions/runs/42",
    runId: "42",
    sbom,
    signatureEvidence: signatures,
  });
  for (const [name, kind] of [
    ["desktop-release.json", "notice"],
    ["desktop-provenance.json", "provenance"],
    ["latest.yml", "update-metadata"],
    ["desktop.cdx.json", "sbom"],
  ])
    f.asset(name, kind, fs.readFileSync(path.join(releaseDir, name)));
  f.save();
  const sourceProvenanceFile = path.join(f.root, "correspondence.json");
  const correspondence = {
    schemaVersion: 1,
    revision,
    publicSource: { repository, commit, tree: "3".repeat(40) },
  };
  fs.writeFileSync(sourceProvenanceFile, JSON.stringify(correspondence));
  const prepare = (output) =>
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, output),
      sourceProvenanceFile,
      fetchImpl: f.fetchImpl,
    });
  const prepared = await prepare("prepared-desktop");
  assert.equal(prepared.plan.name, "Myoxus macOS Client 1.2.3");
  f.state.expectedAssets = prepared.plan.assets.length;
  assert.match(
    prepared.plan.homebrew.source,
    /https:\/\/github.com\/superions\/myoxus\/releases\/download\/macos-client-v1.2.3/,
  );
  const bundle = path.join(
    prepared.output,
    "assets",
    `myoxus-${version}-legal-provenance.tar.gz`,
  );
  assert.deepEqual(
    execFileSync("tar", ["-xzOf", bundle, "desktop-provenance.json"]),
    fs.readFileSync(path.join(releaseDir, "desktop-provenance.json")),
  );
  const options = {
    planFile: path.join(prepared.output, "github-release-plan.json"),
    expectedSha256: prepared.sha256,
    token,
    fetchImpl: f.fetchImpl,
  };
  await publishPreparedRelease(options);
  assert.equal(f.state.release.make_latest, "false");
  assert.equal(
    Buffer.from(f.state.cask.content, "base64").toString(),
    prepared.plan.homebrew.source,
  );
  f.state.cask = undefined;
  assert.equal((await publishPreparedRelease(options)).alreadyPublished, true);
  assert.ok(
    f.state.cask,
    "same-byte retry repairs missing Cask without rebuilding",
  );
  fs.writeFileSync(
    sourceProvenanceFile,
    JSON.stringify({ ...correspondence, revision: "9".repeat(40) }),
  );
  await assert.rejects(
    prepare("wrong-desktop-source"),
    /does not match the build revision/,
  );
  fs.writeFileSync(sourceProvenanceFile, JSON.stringify(correspondence));
  const item = f.input.assets.find((a) => a.name.endsWith("arm64.dmg"));
  f.bodies.set(item.url, Buffer.from("tampered product"));
  await assert.rejects(prepare("wrong-desktop-bytes"), /bytes differ/);
});

test("failed upload stays a draft; same-byte retry completes once and is idempotent", async (t) => {
  const f = fixture(t);
  let ghcrVerified = false;
  const prepared = await prepareRelease({
    inputFile: f.inputFile,
    outputDir: path.join(f.root, "prepared"),
    fetchImpl: f.fetchImpl,
  });
  const options = {
    planFile: path.join(prepared.output, "github-release-plan.json"),
    expectedSha256: prepared.sha256,
    token,
    fetchImpl: f.fetchImpl,
    copyContainers: async (containers, releaseVersion) => {
      assert.equal(releaseVersion, version);
      assert.deepEqual(
        containers.map(({ source }) => source),
        f.input.containers.map(({ coordinate }) => coordinate),
      );
      if (!ghcrVerified) throw new Error("GHCR digest verification failed");
    },
  };
  await assert.rejects(
    publishPreparedRelease(options),
    /GHCR digest verification failed/,
  );
  assert.equal(f.state.writes.length, 0);
  ghcrVerified = true;
  f.state.failNextUpload = true;
  await assert.rejects(publishPreparedRelease(options), /HTTP 503/);
  assert.equal(f.state.release.draft, true);
  assert.equal(f.state.tagCommit, undefined);
  assert.equal((await publishPreparedRelease(options)).alreadyPublished, false);
  for (const { coordinate } of f.input.containers) {
    assert.ok(
      f.state.release.body.includes(
        coordinate.replace("git.blume29.de/myoxus/", "ghcr.io/superions/"),
      ),
    );
  }
  const writes = f.state.writes.length;
  assert.equal((await publishPreparedRelease(options)).alreadyPublished, true);
  assert.equal(f.state.writes.length, writes);
  f.state.assets[0].digest = "sha256:" + "f".repeat(64);
  await assert.rejects(
    publishPreparedRelease(options),
    /immutable asset has different bytes/,
  );
  delete f.state.assets[0].digest;
  assert.equal((await publishPreparedRelease(options)).alreadyPublished, true);
  f.state.assets[0].bytes[0] ^= 1;
  await assert.rejects(
    publishPreparedRelease(options),
    /immutable asset has different bytes/,
  );
  assert.equal(
    f.state.writes.length,
    writes,
    "conflicts must not mutate existing assets",
  );
});

test("publication rejects a different reviewed plan, changed local bytes and an existing foreign tag before writes", async (t) => {
  const f = fixture(t);
  const prepared = await prepareRelease({
    inputFile: f.inputFile,
    outputDir: path.join(f.root, "prepared"),
    fetchImpl: f.fetchImpl,
  });
  const options = {
    planFile: path.join(prepared.output, "github-release-plan.json"),
    expectedSha256: prepared.sha256,
    token,
    fetchImpl: f.fetchImpl,
  };
  await assert.rejects(
    publishPreparedRelease({ ...options, expectedSha256: "f".repeat(64) }),
    /reviewed SHA-256/,
  );
  f.state.tagCommit = "b".repeat(40);
  await assert.rejects(publishPreparedRelease(options), /immutable tag/);
  f.state.tagCommit = undefined;
  fs.appendFileSync(
    path.join(prepared.output, "assets", prepared.plan.assets[0].name),
    "tamper",
  );
  await assert.rejects(
    publishPreparedRelease(options),
    /Prepared bytes changed/,
  );
  assert.equal(f.state.writes.length, 0);
});

test("GHCR dispatch stages only missing OCI images in an ephemeral draft and cleans up on success or failure", async () => {
  const containers = githubContainers([
    {
      role: "server",
      coordinate: `git.blume29.de/myoxus/myoxus@sha256:${"a".repeat(64)}`,
    },
    {
      role: "web",
      coordinate: `git.blume29.de/myoxus/myoxus-web-frontend@sha256:${"b".repeat(64)}`,
    },
    {
      role: "admin",
      coordinate: `git.blume29.de/myoxus/myoxus-admin-frontend@sha256:${"c".repeat(64)}`,
    },
  ]);

  const runScenario = async ({ conclusion }) => {
    const drafts = [
      { id: 90, draft: true, name: `myoxus-ghcr-staging-${version}` },
      { id: 91, draft: true, name: `Myoxus ${version}` },
    ];
    let nextId = 100;
    let nextAssetId = 500;
    let dispatchedInputs;
    let polls = 0;
    let verified = false;
    const uploadedPaths = [];

    const fetchImpl = async (url, options = {}) => {
      const u = new URL(url);
      const method = options.method ?? "GET";
      if (u.pathname.endsWith("/releases") && method === "GET")
        return response([...drafts]);
      if (u.pathname.endsWith("/releases") && method === "POST") {
        const body = JSON.parse(options.body);
        assert.equal(body.draft, true);
        const created = { id: nextId++, ...body };
        drafts.push(created);
        return response(created, 201);
      }
      if (/\/releases\/\d+$/.test(u.pathname) && method === "DELETE") {
        const id = Number(u.pathname.split("/").at(-1));
        const idx = drafts.findIndex((d) => d.id === id);
        if (idx >= 0) drafts.splice(idx, 1);
        return new Response(null, { status: 204 });
      }
      if (
        u.pathname.endsWith(
          "/actions/workflows/copy-release-containers.yml/dispatches",
        ) &&
        method === "POST"
      ) {
        const body = JSON.parse(options.body);
        assert.equal(body.ref, "main");
        dispatchedInputs = body.inputs;
        return response({ workflow_run_id: 777 }, 200);
      }
      if (u.pathname.endsWith("/actions/runs/777") && method === "GET") {
        polls += 1;
        if (polls === 1) return response({}, 404);
        return response({ status: "completed", conclusion });
      }
      throw new Error(`Unexpected GHCR staging request ${method} ${url}`);
    };

    const call = () =>
      dispatchContainerCopy(containers, version, token, fetchImpl, {
        findMissing: (all) => all.filter((c) => c.role !== "admin"),
        exportOci: async (entry, tarPath) => {
          const payload = Buffer.from(`oci-${entry.role}`);
          fs.writeFileSync(tarPath, payload);
          uploadedPaths.push(tarPath);
          return { size: payload.length, sha256: digest(payload) };
        },
        uploadAsset: async (uploadUrl, filePath) => {
          assert.ok(fs.existsSync(filePath));
          assert.match(uploadUrl, /\/releases\/100\/assets\?name=oci-/);
          return { id: nextAssetId++ };
        },
        verifyContainers: () => {
          verified = true;
        },
        sleep: async () => {},
      });

    if (conclusion === "success") {
      await call();
      assert.equal(verified, true);
    } else {
      await assert.rejects(call, /GHCR copy ended with failure/);
      assert.equal(verified, false);
    }
    assert.deepEqual(
      drafts.map((d) => d.id),
      [91],
      "stale and ephemeral staging drafts must be removed while unrelated drafts remain",
    );
    for (const p of uploadedPaths) assert.equal(fs.existsSync(p), false);
    return dispatchedInputs;
  };

  const inputs = await runScenario({ conclusion: "success" });
  assert.equal(inputs.server_asset_id, "500");
  assert.equal(inputs.server_asset_sha256, digest(Buffer.from("oci-server")));
  assert.equal(inputs.web_asset_id, "501");
  assert.equal(inputs.web_asset_sha256, digest(Buffer.from("oci-web")));
  assert.equal(inputs.admin_asset_id, undefined);
  assert.equal(inputs.admin_asset_sha256, undefined);

  await runScenario({ conclusion: "failure" });
});

test("selfhost copy admits paired agent plugin ZIPs and .sha256 sidecars with exact provenance and fails closed on drift", async (t) => {
  const f = fixture(t);
  const antigravityName = `myoxus-antigravity-plugin-${version}.zip`;
  const codexName = `myoxus-codex-plugin-${version}.zip`;
  const antigravityBytes = Buffer.from("deterministic antigravity zip bytes");
  const codexBytes = Buffer.from("deterministic codex zip bytes");
  const antigravitySha = digest(antigravityBytes);
  const codexSha = digest(codexBytes);
  const antigravitySidecar = Buffer.from(
    `${antigravitySha}  ${antigravityName}\n`,
  );
  const codexSidecar = Buffer.from(`${codexSha}  ${codexName}\n`);

  const setProvenance = (mutate) => {
    const prov = {
      schemaVersion: 1,
      revision,
      publicSource: {
        repository,
        commit,
        tree: "3".repeat(40),
      },
      boundaries: [
        { id: "server", status: "ready" },
        { id: "frontends", status: "ready" },
        {
          id: "agent-plugins",
          status: "ready",
          producer: "build/scripts/release/package-agent-plugins.mjs",
          revision,
          version,
          artifacts: [
            {
              target: "antigravity",
              filename: antigravityName,
              sha256: antigravitySha,
              sidecar: `${antigravityName}.sha256`,
              sidecarSha256: digest(antigravitySidecar),
            },
            {
              target: "codex",
              filename: codexName,
              sha256: codexSha,
              sidecar: `${codexName}.sha256`,
              sidecarSha256: digest(codexSidecar),
            },
          ],
        },
      ],
      summary: {
        inReleaseBlocked: [],
        inReleaseReady: ["server", "frontends", "agent-plugins"],
      },
    };
    if (mutate) mutate(prov);
    const bytes = Buffer.from(JSON.stringify(prov));
    const entry = f.input.assets.find((a) => a.kind === "provenance");
    f.bodies.set(entry.url, bytes);
    entry.sha256 = digest(bytes);
    entry.size = bytes.length;
  };

  setProvenance();
  f.asset(antigravityName, "agent-plugin", antigravityBytes);
  f.asset(
    `${antigravityName}.sha256`,
    "agent-plugin-checksum",
    antigravitySidecar,
  );
  f.asset(codexName, "agent-plugin", codexBytes);
  f.asset(`${codexName}.sha256`, "agent-plugin-checksum", codexSidecar);
  f.save();

  const prepared = await prepareRelease({
    inputFile: f.inputFile,
    outputDir: path.join(f.root, "prepared-plugins"),
    fetchImpl: f.fetchImpl,
  });
  // 4 direct plugin assets + legal-provenance.tar.gz + GITHUB-SHA256SUMS
  assert.equal(prepared.plan.assets.length, 6);
  for (const name of [
    antigravityName,
    `${antigravityName}.sha256`,
    codexName,
    `${codexName}.sha256`,
  ]) {
    assert.ok(
      prepared.plan.assets.some((a) => a.name === name),
      `expected direct release asset ${name}`,
    );
  }
  const sums = fs.readFileSync(
    path.join(prepared.output, "assets", "GITHUB-SHA256SUMS"),
    "utf8",
  );
  assert.ok(sums.includes(`${antigravitySha}  ${antigravityName}\n`));
  assert.ok(sums.includes(`${codexSha}  ${codexName}\n`));
  assert.match(prepared.plan.body, /\*\*AI agent plugins\*\*/);
  assert.ok(prepared.plan.body.includes(antigravityName));
  assert.ok(prepared.plan.body.includes(codexName));

  f.state.expectedAssets = prepared.plan.assets.length;
  const published = await publishPreparedRelease({
    planFile: path.join(prepared.output, "github-release-plan.json"),
    expectedSha256: prepared.sha256,
    token,
    fetchImpl: f.fetchImpl,
    copyContainers: async () => {},
  });
  assert.equal(published.alreadyPublished, false);
  assert.equal(f.state.assets.length, 6);

  // Negative 1: sidecar content disagrees with paired ZIP SHA-256
  const codexSidecarAsset = f.input.assets.find(
    (a) => a.name === `${codexName}.sha256`,
  );
  const badSidecarBytes = Buffer.from(`${"0".repeat(64)}  ${codexName}\n`);
  f.bodies.set(codexSidecarAsset.url, badSidecarBytes);
  codexSidecarAsset.sha256 = digest(badSidecarBytes);
  codexSidecarAsset.size = badSidecarBytes.length;
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "bad-sidecar"),
      fetchImpl: f.fetchImpl,
    }),
    /sidecar checksum does not match/i,
  );
  // Restore valid sidecar
  f.bodies.set(codexSidecarAsset.url, codexSidecar);
  codexSidecarAsset.sha256 = digest(codexSidecar);
  codexSidecarAsset.size = codexSidecar.length;

  // Negative 2: provenance omits or mismatches agent-plugins boundary
  setProvenance((prov) => {
    prov.boundaries = prov.boundaries.filter((b) => b.id !== "agent-plugins");
  });
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "missing-plugin-boundary"),
      fetchImpl: f.fetchImpl,
    }),
    /agent-plugins provenance boundary/i,
  );
  setProvenance((prov) => {
    prov.boundaries.find((b) => b.id === "agent-plugins").artifacts[0].sha256 =
      "f".repeat(64);
  });
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "wrong-plugin-provenance-sha"),
      fetchImpl: f.fetchImpl,
    }),
    /provenance checksum differs/i,
  );
  setProvenance();

  // Negative 3: incomplete pair (missing one sidecar)
  const removed = f.input.assets.pop();
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "incomplete-plugins"),
      fetchImpl: f.fetchImpl,
    }),
    /Incomplete agent plugin asset set/,
  );
  f.input.assets.push(removed);

  // Negative 4: wrong version in plugin filename
  const agAsset = f.input.assets.find((a) => a.name === antigravityName);
  agAsset.name = "myoxus-antigravity-plugin-9.9.9.zip";
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "wrong-plugin-version"),
      fetchImpl: f.fetchImpl,
    }),
    /release version allowlist/,
  );
  agAsset.name = antigravityName;

  // Negative 5: arbitrary desktop/foreign .zip under selfhost scope is blocked
  f.asset(`myoxus-${version}-stable-macos-arm64.zip`, "notice", "foreign zip");
  f.save();
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "foreign-zip"),
      fetchImpl: f.fetchImpl,
    }),
    /must not contain desktop/,
  );
});

test("selfhost preparation honors explicit nativePackageFormats (none, rpm, deb) and fails closed when missing", async (t) => {
  const f = fixture(t);
  const nativeServerRoot = path.join(f.root, "server-release");
  const rpmRun = path.join(nativeServerRoot, `51-${revision}`);
  const rpm = `packages/rpm/myoxus-server-${version}+git.${"4".repeat(12)}-1.x86_64.rpm`;
  const sbomPath = "bundle/myoxus-server-linux-x64/legal/sbom/server.cdx.json";
  const sbomBytes = JSON.stringify({
    metadata: {
      component: {
        version,
        properties: [{ name: "myoxus:git-revision", value: "5".repeat(40) }],
      },
    },
  });
  for (const [relative, bytes] of [
    [rpm, "qualified RPM-only bytes"],
    [sbomPath, sbomBytes],
  ]) {
    fs.mkdirSync(path.dirname(path.join(rpmRun, relative)), {
      recursive: true,
    });
    fs.writeFileSync(path.join(rpmRun, relative), bytes);
  }
  fs.writeFileSync(
    path.join(rpmRun, "SHA256SUMS"),
    [
      `${digest(Buffer.from("qualified RPM-only bytes"))}  ${rpm}\n`,
      `${digest(Buffer.from(sbomBytes))}  ${sbomPath}\n`,
    ].join(""),
  );

  // Container-only publication skips native packages explicitly.
  const nonePrepared = await prepareRelease({
    inputFile: f.inputFile,
    outputDir: path.join(f.root, "native-none"),
    fetchImpl: f.fetchImpl,
    nativeServerRoot: path.join(f.root, "missing-server-release"),
    nativePackageFormats: "none",
  });
  assert.deepEqual(nonePrepared.plan.assets.map((a) => a.name).sort(), [
    "GITHUB-SHA256SUMS",
    `myoxus-${version}-legal-provenance.tar.gz`,
  ]);

  // RPM-only publication succeeds against an RPM-only server-release run.
  const rpmPrepared = await prepareRelease({
    inputFile: f.inputFile,
    outputDir: path.join(f.root, "native-rpm"),
    fetchImpl: f.fetchImpl,
    nativeServerRoot,
    nativePackageFormats: "rpm",
  });
  assert.ok(
    rpmPrepared.plan.assets.some((a) => a.name.endsWith(".rpm")),
    "RPM-only plan must contain the RPM asset",
  );
  assert.ok(
    !rpmPrepared.plan.assets.some((a) => a.name.endsWith(".deb")),
    "RPM-only plan must not invent a DEB asset",
  );

  // Default 'all' and 'deb' fail closed when the accepted run lacks a DEB.
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "native-all-missing-deb"),
      fetchImpl: f.fetchImpl,
      nativeServerRoot,
      nativePackageFormats: "all",
    }),
    /contains requested format/,
  );
  await assert.rejects(
    prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "native-deb-missing"),
      fetchImpl: f.fetchImpl,
      nativeServerRoot,
      nativePackageFormats: "deb",
    }),
    /contains requested format/,
  );
});

test("selfhost SemVer prerelease (1.0.0-rc.1, 1.0.0-beta.1) and GA (1.0.0) derive prerelease, tilde native packages, headers, Latest gating, and container backfill", async (t) => {
  assert.equal(nativeServerPackageVersion("1.0.0"), "1.0.0");
  assert.equal(nativeServerPackageVersion("1.0.0-rc.1"), "1.0.0~rc.1");
  assert.equal(nativeServerPackageVersion("1.0.0-beta.2"), "1.0.0~beta.2");
  assert.equal(
    nativeServerPackageVersion("1.0.0-rc.1-hotfix"),
    "1.0.0~rc.1.hotfix",
  );
  // Direct GHCR version-guard checks: admit SemVer GA & prerelease, reject invalid/tilde strings.
  assert.doesNotThrow(() => assertReleaseVersion("1.0.0"));
  assert.doesNotThrow(() => assertReleaseVersion("1.0.0-rc.1"));
  assert.doesNotThrow(() => assertReleaseVersion("1.0.0-beta.2"));
  assert.throws(
    () => assertReleaseVersion("1.0.0~rc.1"),
    /complete release version/,
  );

  const seedNativeRun = (root, relVersion) => {
    const nativeVersion = nativeServerPackageVersion(relVersion);
    const nativeRun = path.join(root, "server-release", `77-${revision}`);
    const deb = `packages/deb/myoxus-server_${nativeVersion}+git.${"4".repeat(12)}_amd64.deb`;
    const rpm = `packages/rpm/myoxus-server-${nativeVersion}+git.${"4".repeat(12)}-1.x86_64.rpm`;
    const sbomPath =
      "bundle/myoxus-server-linux-x64/legal/sbom/server.cdx.json";
    const sbomBytes = JSON.stringify({
      metadata: {
        component: {
          version: relVersion,
          properties: [{ name: "myoxus:git-revision", value: "5".repeat(40) }],
        },
      },
    });
    for (const [relative, bytes] of [
      [deb, `DEB bytes for ${relVersion}`],
      [rpm, `RPM bytes for ${relVersion}`],
      [sbomPath, sbomBytes],
    ]) {
      fs.mkdirSync(path.dirname(path.join(nativeRun, relative)), {
        recursive: true,
      });
      fs.writeFileSync(path.join(nativeRun, relative), bytes);
    }
    fs.writeFileSync(
      path.join(nativeRun, "SHA256SUMS"),
      [
        `${digest(Buffer.from(`DEB bytes for ${relVersion}`))}  ${deb}\n`,
        `${digest(Buffer.from(`RPM bytes for ${relVersion}`))}  ${rpm}\n`,
        `${digest(Buffer.from(sbomBytes))}  ${sbomPath}\n`,
      ].join(""),
    );
    return path.join(root, "server-release");
  };

  // 1. 1.0.0-rc.1 prerelease: tilde DEB/RPM, prerelease=true, no latestServer, Release Candidate header, GHCR backfill admitted.
  {
    const f = fixture(t, { version: "1.0.0-rc.1" });
    const nativeServerRoot = seedNativeRun(f.root, "1.0.0-rc.1");
    const prepared = await prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "prepared-rc"),
      fetchImpl: f.fetchImpl,
      nativeServerRoot,
    });
    assert.equal(prepared.plan.version, "1.0.0-rc.1");
    assert.equal(prepared.plan.tag, "v1.0.0-rc.1");
    assert.equal(prepared.plan.prerelease, true);
    assert.equal(prepared.plan.latestServer, undefined);
    assert.ok(
      prepared.plan.body.includes("## Myoxus 1.0.0-rc.1 · Release Candidate\n"),
    );
    assert.equal(prepared.plan.body.includes(" · Beta"), false);
    assert.ok(
      prepared.plan.assets.some((a) =>
        a.name.startsWith("myoxus-server_1.0.0-rc.1+git."),
      ),
      "GitHub DEB asset name must replace ~ with - to avoid GitHub upload renaming",
    );
    assert.ok(
      prepared.plan.assets.some((a) =>
        a.name.startsWith("myoxus-server-1.0.0-rc.1+git."),
      ),
      "GitHub RPM asset name must replace ~ with - to avoid GitHub upload renaming",
    );
    assert.equal(
      prepared.plan.assets.some((a) => a.name.includes("~")),
      false,
      "GitHub release assets must never contain ~",
    );

    f.state.latest = { id: 10, tag_name: "v0.42.23" };
    f.state.expectedAssets = prepared.plan.assets.length;
    await publishPreparedRelease({
      planFile: path.join(prepared.output, "github-release-plan.json"),
      expectedSha256: prepared.sha256,
      token,
      fetchImpl: f.fetchImpl,
      copyContainers: async () => {},
    });
    assert.equal(f.state.release.prerelease, true);
    assert.equal(f.state.release.make_latest, "false");
    assert.equal(
      f.state.latest.tag_name,
      "v0.42.23",
      "RC prerelease must never advance GitHub Latest",
    );

    // Backfill accepts SemVer prerelease versions like 1.0.0-rc.1.
    let backfilledVersion;
    const backfillResult = await backfillGithubContainers({
      version: "1.0.0-rc.1",
      token,
      fetchImpl: f.fetchImpl,
      copyContainers: async (_containers, ver) => {
        backfilledVersion = ver;
      },
    });
    assert.equal(backfilledVersion, "1.0.0-rc.1");
    assert.equal(backfillResult.updated, false);

    // Fail closed if a prerelease version claims prerelease=false.
    f.input.prerelease = false;
    f.save();
    await assert.rejects(
      prepareRelease({
        inputFile: f.inputFile,
        outputDir: path.join(f.root, "rc-false-prerelease"),
        fetchImpl: f.fetchImpl,
        nativeServerRoot,
      }),
      /prerelease status must match SemVer/,
    );
  }

  // 2. 1.0.0-beta.1 retains " · Beta" and non-beta/rc prereleases (e.g. 1.0.0-alpha.1) render " · Prerelease".
  {
    const f = fixture(t, { version: "1.0.0-beta.1" });
    const prepared = await prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "prepared-beta"),
      fetchImpl: f.fetchImpl,
      nativePackageFormats: "none",
    });
    assert.equal(prepared.plan.prerelease, true);
    assert.ok(prepared.plan.body.includes("## Myoxus 1.0.0-beta.1 · Beta\n"));
  }
  {
    const f = fixture(t, { version: "1.0.0-alpha.1" });
    const prepared = await prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "prepared-alpha"),
      fetchImpl: f.fetchImpl,
      nativePackageFormats: "none",
    });
    assert.equal(prepared.plan.prerelease, true);
    assert.ok(
      prepared.plan.body.includes("## Myoxus 1.0.0-alpha.1 · Prerelease\n"),
    );
  }

  // 3. 1.0.0 GA: standard DEB/RPM, prerelease=false, latestServer=true, clean "## Myoxus 1.0.0" header, advances Latest.
  {
    const f = fixture(t, { version: "1.0.0" });
    const nativeServerRoot = seedNativeRun(f.root, "1.0.0");
    const prepared = await prepareRelease({
      inputFile: f.inputFile,
      outputDir: path.join(f.root, "prepared-ga"),
      fetchImpl: f.fetchImpl,
      nativeServerRoot,
    });
    assert.equal(prepared.plan.version, "1.0.0");
    assert.equal(prepared.plan.tag, "v1.0.0");
    assert.equal(prepared.plan.prerelease, false);
    assert.equal(prepared.plan.latestServer, true);
    assert.ok(prepared.plan.body.includes("## Myoxus 1.0.0\n"));
    assert.equal(prepared.plan.body.includes(" · Beta"), false);
    assert.equal(prepared.plan.body.includes(" · Release Candidate"), false);

    f.state.latest = { id: 10, tag_name: "v0.42.23" };
    f.state.expectedAssets = prepared.plan.assets.length;
    await publishPreparedRelease({
      planFile: path.join(prepared.output, "github-release-plan.json"),
      expectedSha256: prepared.sha256,
      token,
      fetchImpl: f.fetchImpl,
      copyContainers: async () => {},
    });
    assert.equal(f.state.release.prerelease, false);
    assert.equal(f.state.latest.tag_name, "v1.0.0");

    // Fail closed if a stable GA version claims prerelease=true.
    f.input.prerelease = true;
    f.save();
    await assert.rejects(
      prepareRelease({
        inputFile: f.inputFile,
        outputDir: path.join(f.root, "ga-true-prerelease"),
        fetchImpl: f.fetchImpl,
        nativeServerRoot,
      }),
      /prerelease status must match SemVer/,
    );
  }
});
