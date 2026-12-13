// SPDX-License-Identifier: AGPL-3.0-or-later
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { generateVirgultumProvenance } from "../ci/generate-virgultum-source-provenance.mjs";
import {
  collectScopedFiles,
  deterministicAssetHash,
  loadReuseAnnotations,
  parseFileSpdx,
  parseTopOfFileSpdxLicenses,
  pathMatches,
  validateProvenance,
} from "../ci/verify-client-source-provenance.mjs";

const LICENSE_FILE_NAMES = new Set([
  "COPYING",
  "LICENSE",
  "LICENSE.md",
  "LICENSE.txt",
  "NOTICE",
  "NOTICE.md",
  "NOTICE.txt",
  "THIRD_PARTY_LICENSES.md",
  "THIRD-PARTY-NOTICES",
]);

async function formatJsonFile(filePath, value) {
  const serialized = JSON.stringify(value, null, 2) + "\n";
  try {
    const { format, resolveConfig } = await import("prettier");
    return await format(serialized, {
      ...(await resolveConfig(filePath)),
      parser: "json",
    });
  } catch {
    // CI runs without root node_modules installed; fall back to canonical 2-space JSON.
    return serialized;
  }
}

function isSameJsonValue(filePath, value) {
  if (!fs.existsSync(filePath)) return false;
  try {
    return (
      JSON.stringify(JSON.parse(fs.readFileSync(filePath, "utf8"))) ===
      JSON.stringify(value)
    );
  } catch {
    return false;
  }
}

async function writeJsonIfChanged(filePath, value) {
  if (isSameJsonValue(filePath, value)) return false;
  fs.writeFileSync(filePath, await formatJsonFile(filePath, value));
  return true;
}

// Silence is not an origin decision. Only a reviewed grant or an explicit
// Myoxus declaration may put an unlisted path into the M0 inventory.
function classificationConflict(
  root,
  relativeFile,
  canonicalNotice,
  reviewed = false,
) {
  const base = path.basename(relativeFile);
  if (LICENSE_FILE_NAMES.has(base)) {
    return `Embedded license/notice file needs explicit review: ${relativeFile}`;
  }
  const header = parseFileSpdx(root, relativeFile);
  if (header.licenses.some((l) => l !== "AGPL-3.0-or-later")) {
    return `Non-AGPL SPDX license needs explicit review: ${relativeFile} (${header.licenses.join(", ")})`;
  }
  if (header.copyright.some((n) => n !== canonicalNotice)) {
    return `Retained attribution needs explicit review: ${relativeFile}`;
  }
  const buffer = fs.readFileSync(path.join(root, relativeFile));
  if (!buffer.includes(0)) {
    const head = buffer.subarray(0, 8192).toString("utf8");
    for (const line of head.split(/\r?\n/)) {
      if (/TOEVERYTHING/i.test(line)) {
        return `Upstream attribution marker needs explicit review: ${relativeFile}`;
      }
      if (
        /\bCopyright\b/i.test(line) &&
        !/(?:Daniel Scharf|Myoxus)/i.test(line) &&
        !/SPDX-FileCopyrightText/i.test(line)
      ) {
        return `Third-party copyright line needs explicit review: ${relativeFile}`;
      }
    }
  }
  if (
    !reviewed &&
    !(
      header.copyright.includes(canonicalNotice) &&
      parseTopOfFileSpdxLicenses(root, relativeFile, buffer).includes(
        "AGPL-3.0-or-later",
      )
    )
  ) {
    return (
      "Missing explicit Myoxus ownership and license. Review and classify: " +
      relativeFile
    );
  }
  return null;
}

function reviewedMyoxusFile({ policy, components }, file) {
  if (policy.reviewedMyoxusFiles?.includes(file)) return true;
  return components.some(
    (c) =>
      c.origin === "M0" &&
      c.licenseExpression === "AGPL-3.0-or-later" &&
      c.copyrightNotices?.length === 1 &&
      c.copyrightNotices[0] === policy.canonicalMyoxusCopyright &&
      (c.paths.includes(file) ||
        (c.generatedFrom &&
          c.paths.some((p) => pathMatches(file, p)) &&
          policy.generatedSourceRoots?.some(
            (r) =>
              file.startsWith(r.path) &&
              r.origin === c.origin &&
              r.licenseExpression === c.licenseExpression,
          ))),
  );
}

function ensureMyoxusComponentCoverage(manifest, file, presentClientFiles) {
  const existing = manifest.components.filter((c) =>
    c.paths.some((p) => pathMatches(file, p)),
  );
  if (existing.some((c) => c.origin.split("/").includes("M0"))) {
    // Also keep explicit artwork inventory synced when new branding artwork is added.
    if (file.startsWith("client/branding/artwork/")) {
      const artwork = manifest.components.find(
        (c) => c.id === "client-approved-artwork",
      );
      if (artwork && !artwork.paths.includes(file)) {
        artwork.paths.push(file);
        artwork.paths.sort();
      }
    }
    return;
  }
  const addExactPath = (componentId) => {
    const comp = manifest.components.find((c) => c.id === componentId);
    if (!comp || !comp.origin.split("/").includes("M0")) {
      throw new Error(
        `No approved Myoxus component (${componentId}) for ${file}`,
      );
    }
    if (!comp.paths.includes(file)) {
      comp.paths.push(file);
      comp.paths.sort();
    }
  };
  if (
    file.startsWith("client/apps/electron/") ||
    file.startsWith("client/apps/electron-renderer/")
  ) {
    addExactPath("client-electron-myoxus");
    return;
  }
  if (file.startsWith("client/libs/bpmn-editor/")) {
    addExactPath("client-bpmn-myoxus-additions");
    return;
  }
  if (file.startsWith("client/libs/core/public/document-bundles/")) {
    addExactPath("client-native-document-bundles");
    return;
  }
  if (file.startsWith("client/libs/media-capture/")) {
    addExactPath("client-libs-media-capture-outer");
    return;
  }
  if (file.startsWith("client/libs/")) {
    const shared = manifest.components.find(
      (c) => c.id === "client-shared-forkline",
    );
    const parts = file.split("/");
    if (shared && parts.length >= 4) {
      const pkgGlob = `client/libs/${parts[2]}/**`;
      if (!shared.paths.includes(pkgGlob)) {
        shared.paths.push(pkgGlob);
        shared.paths.sort();
      }
      return;
    }
  }
  // Fallback for test fixtures or single-component manifests with an M0 component.
  const fallback = manifest.components.find((c) => c.origin === "M0");
  if (fallback && presentClientFiles.has(file)) {
    fallback.paths.push(file);
    fallback.paths.sort();
    return;
  }
  throw new Error(`No approved Myoxus component for ${file}`);
}

/** Refresh derived inventories automatically during release; still reject third-party conflicts. */
export function refreshClientInventories(root) {
  const file = path.join(root, "client/provenance/components.json");
  const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  const files = collectScopedFiles(root, manifest.policy.scopedFiles.roots);
  const presentFull = new Set(files);
  const present = new Set(files.map((p) => p.slice(7)));

  // Synchronize client package.json licenses: remove deleted packages and admit new AGPL packages.
  if (manifest.policy.packageLicenses) {
    const packageFiles = files.filter((p) => p.endsWith("/package.json"));
    const packageSet = new Set(packageFiles);
    for (const existingPkg of Object.keys(manifest.policy.packageLicenses)) {
      if (!packageSet.has(existingPkg)) {
        delete manifest.policy.packageLicenses[existingPkg];
      }
    }
    for (const pkgFile of packageFiles) {
      if (manifest.policy.packageLicenses[pkgFile]) continue;
      const pkg = JSON.parse(fs.readFileSync(path.join(root, pkgFile), "utf8"));
      if (pkg.license !== "AGPL-3.0-or-later") {
        throw new Error(
          `New client package with non-AGPL license needs explicit review: ${pkgFile} (${String(pkg.license)})`,
        );
      }
      manifest.policy.packageLicenses[pkgFile] = pkg.license;
    }
  }

  const annotations = loadReuseAnnotations(root);
  const original = structuredClone(annotations);
  for (const annotation of annotations) {
    const paths = Array.isArray(annotation.path)
      ? annotation.path
      : [annotation.path];
    annotation.path = paths.filter((p) => present.has(p));
  }
  const annotated = new Set(annotations.flatMap((a) => a.path));
  const notice = manifest.policy.canonicalMyoxusCopyright;
  const added = [];
  for (const scopedFile of files) {
    if (annotated.has(scopedFile.slice(7))) continue;
    const conflict = classificationConflict(
      root,
      scopedFile,
      notice,
      reviewedMyoxusFile(manifest, scopedFile),
    );
    if (conflict) throw new Error(conflict);
    ensureMyoxusComponentCoverage(manifest, scopedFile, presentFull);
    added.push(scopedFile.slice(7));
  }
  if (added.length) {
    const existingM0 = annotations.find(
      (a) =>
        a["X-Myoxus-Origin"] === "M0" &&
        a["SPDX-License-Identifier"] === "AGPL-3.0-or-later" &&
        a["SPDX-FileCopyrightText"] === notice &&
        !a["X-Myoxus-LicenseException"] &&
        !a.precedence,
    );
    if (existingM0) {
      existingM0.path = [...new Set([...existingM0.path, ...added])].sort();
    } else {
      annotations.push({
        "SPDX-FileCopyrightText": notice,
        "SPDX-License-Identifier": "AGPL-3.0-or-later",
        "X-Myoxus-Origin": "M0",
        path: added.sort(),
      });
    }
  }
  manifest.policy.scopedFiles.pathCount = files.length;
  manifest.policy.scopedFiles.pathSha256 = createHash("sha256")
    .update(files.join("\n") + "\n")
    .digest("hex");
  const extensions = new Set(
    manifest.policy.bundledAssets.extensions.map((e) => "." + e),
  );
  const assets = files.filter((f) =>
    extensions.has(path.extname(f).toLowerCase()),
  );
  const hash = deterministicAssetHash(root, assets);
  manifest.policy.bundledAssets.pathCount = assets.length;
  manifest.policy.bundledAssets.contentSha256 = hash;
  if (assets.length)
    Object.assign(
      manifest.components.find((c) => c.id === "client-bundled-assets"),
      { paths: assets, contentSha256: hash },
    );
  if (!isSameJsonValue(file, manifest)) {
    fs.writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n");
  }
  const reuse = path.join(root, "client/REUSE.toml");
  if (JSON.stringify(annotations) !== JSON.stringify(original)) {
    // Preserve reviewed notices, comments and formatting outside path lists.
    const [prefix, ...blocks] = fs
      .readFileSync(reuse, "utf8")
      .split(/^\[\[annotations\]\][ \t]*\r?\n/m);
    if (blocks.length !== original.length)
      throw new Error("Cannot safely update client/REUSE.toml");
    const updated = annotations.map((entry, i) => {
      if (!entry.path.length) return "";
      const start = "[[annotations]]\n";
      if (JSON.stringify(original[i]?.path) === JSON.stringify(entry.path))
        return start + blocks[i];
      const paths =
        "path = [\n" +
        entry.path.map((p) => "  " + JSON.stringify(p) + ",\n").join("") +
        "]";
      if (!original[i])
        return (
          start +
          Object.entries(entry)
            .map(([k, v]) =>
              k === "path" ? paths : k + " = " + JSON.stringify(v),
            )
            .join("\n") +
          "\n"
        );
      return (
        start +
        blocks[i].replace(
          /^path\s*=\s*(?:\[\r?\n[\s\S]*?^\]|\[.*\]|".*")/m,
          () => paths,
        )
      );
    });
    fs.writeFileSync(reuse, prefix + updated.join(""));
  }
  const findings = validateProvenance(root);
  if (findings.length) throw new Error(findings.join("\n"));
  console.log(
    `Client inventories refreshed: ${files.length} files, ${assets.length} assets; ${added.length} newly classified files.`,
  );
}

/** Refresh publication-only inventories over an older, unchanged product tree. */
export function refreshPublicClientInventories(root, reviewedPolicy) {
  const file = path.join(root, "client/provenance/components.json");
  const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  const files = collectScopedFiles(root, manifest.policy.scopedFiles.roots);
  for (const name of files) {
    if (
      manifest.components.some((c) => c.paths.some((p) => pathMatches(name, p)))
    )
      continue;
    // Only a path-exact, reviewed Myoxus grant can repair a missing component.
    // Existing attribution and third-party components are never replaced.
    const grant = reviewedPolicy.components.find(
      (c) =>
        c.paths.includes(name) &&
        c.origin === "M0" &&
        c.licenseExpression === "AGPL-3.0-or-later" &&
        JSON.stringify(c.copyrightNotices) ===
          JSON.stringify([manifest.policy.canonicalMyoxusCopyright]),
    );
    const original =
      grant && manifest.components.find((c) => c.id === grant.id);
    const identity = (c) => JSON.stringify({ ...c, paths: undefined });
    if (!original || identity(original) !== identity(grant))
      throw new Error(
        `No identical path-exact reviewed publication grant for ${name}`,
      );
    original.paths.push(name);
    original.paths.sort();
  }
  fs.writeFileSync(file, JSON.stringify(manifest, null, 2) + "\n");
  refreshClientInventories(root);
}

function collectVirgultumTrackedFiles(root) {
  if (fs.existsSync(path.join(root, ".git"))) {
    return execFileSync("git", ["ls-files", "-z", "virgultum"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 32 * 1024 * 1024,
    })
      .split("\0")
      .filter(Boolean)
      .filter(
        (p) =>
          !p.startsWith("virgultum/provenance/") &&
          !p.startsWith("virgultum/icons/dist/"),
      )
      .sort();
  }
  const files = [];
  const base = path.join(root, "virgultum");
  if (!fs.existsSync(base)) return files;
  const stack = [base];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const absolute = path.join(current, entry.name);
      const rel = path.relative(root, absolute).replaceAll("\\", "/");
      if (rel === "virgultum/provenance" || rel === "virgultum/icons/dist") {
        continue;
      }
      if (entry.isDirectory()) stack.push(absolute);
      else if (entry.isFile()) files.push(rel);
    }
  }
  return files.sort();
}

async function refreshServerFontInventory(root) {
  const file = path.join(root, "server/provenance/components.json");
  const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
  const component = manifest.components.find(
    (c) => c.id === "google-fonts-bundle",
  );
  const fontManifest = "server/static/fonts/manifest.json";
  if (
    JSON.stringify(component?.paths) !== JSON.stringify([fontManifest]) ||
    !component.upstreamRevision?.startsWith("sha256-manifest:")
  )
    throw new Error(
      "Font inventory identity changed; explicit review required",
    );
  // This identity is derived from the manifest; upstream grants and notices are not.
  const digest = createHash("sha256")
    .update(fs.readFileSync(path.join(root, fontManifest)))
    .digest("hex");
  component.sha256 = [digest];
  component.upstreamRevision = `sha256-manifest:${digest}`;
  await writeJsonIfChanged(file, manifest);
}

export async function refreshSourceInventories(root) {
  refreshClientInventories(root);
  const sourcesPath = path.join(root, "virgultum/provenance/sources.json");
  const sources = JSON.parse(fs.readFileSync(sourcesPath, "utf8"));
  const canonicalNotice = "2026-present Daniel Scharf and Myoxus contributors";
  const classified = new Set();
  // Current-byte fingerprints are derived. Original blob identities, origins,
  // license expressions and notices remain the reviewed licensing authority.
  for (const annotation of sources.annotations) {
    annotation.files = annotation.files.filter((entry) =>
      fs.existsSync(path.join(root, entry.path)),
    );
    for (const entry of annotation.files) {
      classified.add(entry.path);
      const absolute = path.join(root, entry.path);
      const header = parseFileSpdx(root, entry.path);
      if (
        header.licenses.some(
          (l) => !annotation.licenseExpression.split(" AND ").includes(l),
        )
      )
        throw new Error(
          `License changed; explicit review required: ${entry.path}`,
        );
      entry.sha256 = createHash("sha256")
        .update(fs.readFileSync(absolute))
        .digest("hex");
    }
  }
  const trackedVirgultum = collectVirgultumTrackedFiles(root);
  const newVirgultumEntries = [];
  for (const relPath of trackedVirgultum) {
    if (classified.has(relPath)) continue;
    const conflict = classificationConflict(root, relPath, canonicalNotice);
    if (conflict) throw new Error(conflict);
    newVirgultumEntries.push({
      path: relPath,
      sha256: createHash("sha256")
        .update(fs.readFileSync(path.join(root, relPath)))
        .digest("hex"),
    });
  }
  if (newVirgultumEntries.length > 0) {
    let m0Annotation = sources.annotations.find(
      (a) =>
        a.origin === "M0" &&
        a.licenseExpression === "AGPL-3.0-or-later" &&
        JSON.stringify(a.copyrightNotices) ===
          JSON.stringify([canonicalNotice]),
    );
    if (!m0Annotation) {
      m0Annotation = {
        origin: "M0",
        licenseExpression: "AGPL-3.0-or-later",
        copyrightNotices: [canonicalNotice],
        files: [],
      };
      sources.annotations.push(m0Annotation);
    }
    m0Annotation.files.push(...newVirgultumEntries);
    m0Annotation.files.sort((a, b) =>
      a.path < b.path ? -1 : a.path > b.path ? 1 : 0,
    );
    console.log(
      `Virgultum inventory refreshed: ${newVirgultumEntries.length} newly classified M0 files.`,
    );
  }
  await writeJsonIfChanged(sourcesPath, sources);
  await writeJsonIfChanged(
    path.join(root, "virgultum/provenance/licenses.json"),
    generateVirgultumProvenance(root),
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const root = path.resolve(process.argv[2] ?? ".");
  if (process.argv.includes("--server")) await refreshServerFontInventory(root);
  await refreshSourceInventories(root);
}
