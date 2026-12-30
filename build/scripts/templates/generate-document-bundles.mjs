// SPDX-License-Identifier: AGPL-3.0-or-later
// Prepare committed native payloads; never author or rewrite document bodies.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { glob, mkdir, readFile, unlink, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { readNativeArchive, readNativeBundle } from "./native-payload.mjs";
import { parse } from "yaml";
import semver from "semver";
import { format, resolveConfig } from "prettier";

const root = fileURLToPath(new URL("../../../", import.meta.url));
const source = path.join(root, "server/templates/documents");
const destination = path.join(root, "client/libs/core/public/document-bundles");
const indexPath = path.join(
  root,
  "client/libs/core/src/modules/template-doc/generated/document-bundles.json",
);
const checksum = (bytes) => createHash("sha256").update(bytes).digest("hex");
const check = process.argv.includes("--check");
assert(
  process.argv.slice(2).every((argument) => argument === "--check"),
  "Unknown argument",
);
// Shipped first-party manifests (base + release-pinned thematic bundles) select
// active native versions; retained components remain pin evidence and must not
// become offline offerings by directory order.
const templatesRoot = path.join(root, "server/templates");
const shippedIndexPath = path.join(templatesRoot, "features/shipped.yaml");
const shippedIndex = parse(await readFile(shippedIndexPath, "utf8"));
assert.equal(
  shippedIndex?.formatVersion,
  1,
  "Unsupported features/shipped.yaml formatVersion",
);
assert.equal(
  typeof shippedIndex.base,
  "string",
  "features/shipped.yaml requires a base manifest path",
);
const shippedBundlePaths = shippedIndex.bundles ?? [];
assert(
  Array.isArray(shippedBundlePaths),
  "features/shipped.yaml bundles must be an array",
);
const manifestPaths = [shippedIndex.base, ...shippedBundlePaths];
assert.equal(
  new Set(manifestPaths).size,
  manifestPaths.length,
  "Duplicate manifest path in features/shipped.yaml",
);
const loadManifest = async (relativePath) => {
  const resolved = path.resolve(templatesRoot, relativePath);
  assert(
    resolved.startsWith(`${templatesRoot}${path.sep}`),
    `Shipped manifest escapes server/templates: ${relativePath}`,
  );
  return parse(await readFile(resolved, "utf8"));
};
const shippedManifests = await Promise.all(manifestPaths.map(loadManifest));
const [base] = shippedManifests;
const bundles = new Map();
const retainedSlugs = new Set();
for (const manifestDoc of shippedManifests) {
  for (const entry of (manifestDoc.exports ?? []).filter(
    (item) => item.document,
  )) {
    const componentKind = (manifestDoc.components ?? []).find(
      (component) => component.id === entry.source.component,
    )?.kind;
    assert(
      componentKind === "documentTemplate" ||
        componentKind === "presentationTemplate" ||
        componentKind === "diagramTemplate",
      `Document export references an unknown or non-template component: ${entry.id}`,
    );
  }
}
const docComponents = shippedManifests.flatMap((manifestDoc) =>
  (manifestDoc.components ?? [])
    .filter((item) => item.kind === "documentTemplate")
    .map((component) => ({ manifestDoc, component })),
);
const decodedComponents = await Promise.all(
  docComponents.map(async ({ manifestDoc, component }) => {
    const filename = path.resolve(templatesRoot, component.path);
    assert(
      filename.startsWith(`${source}${path.sep}`),
      "Document component escapes native source root",
    );
    const bytes = await readFile(filename);
    const decoded = await readNativeBundle(bytes, checksum);
    return { manifestDoc, component, decoded };
  }),
);
for (const { manifestDoc, component, decoded } of decodedComponents) {
  const { manifest } = decoded;
  assert(
    /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(manifest.template_id),
    "Unsafe bundle identity",
  );
  assert(semver.valid(manifest.version), "Invalid bundle version");
  retainedSlugs.add(manifest.template_id);
  const exports = (manifestDoc.exports ?? []).filter(
    (item) => item.source.component === component.id,
  );
  if (!exports.length) continue;
  assert.equal(exports.length, 1, "Ambiguous active document export");
  assert.equal(
    exports[0].source.export,
    `${manifest.template_id}@${manifest.version}`,
    "Document export identity mismatch",
  );
  assert(
    !bundles.has(manifest.template_id),
    `Duplicate active document identity across shipped manifests: ${manifest.template_id}`,
  );
  bundles.set(manifest.template_id, {
    manifest,
    ...decoded,
    component: component.id,
  });
}
const retired = [...retainedSlugs].filter((slug) => !bundles.has(slug)).sort();
// The same configured export selects the release revision, default policy and
// native-client learning order. Adding a guide needs no second delivery list.
const guides = base.exports.flatMap((entry) => {
  if (!entry.document?.newWorkspaceDefault) return [];
  const bundle = [...bundles.values()].find(
    ({ component }) => component === entry.source.component,
  );
  return bundle?.manifest.purpose === "guide"
    ? [bundle.manifest.template_id]
    : [];
});
async function emit(asset, bytes) {
  const filename = path.join(destination, asset);
  const existing = await readFile(filename).catch((error) => {
    if (error.code !== "ENOENT") throw error;
  });
  if (existing)
    assert.equal(
      checksum(existing),
      checksum(bytes),
      "Immutable generated asset drift",
    );
  else {
    assert(!check, `Missing generated asset: ${asset}`);
    await mkdir(path.dirname(filename), { recursive: true });
    await writeFile(filename, bytes);
  }
  return { asset, sha256: checksum(bytes) };
}

async function prepare(content) {
  const signature = content.subarray(0, 4);
  if (!signature.equals(Buffer.from([0x50, 0x4b, 0x03, 0x04]))) {
    assert(
      content[0] !== 0x50 || content[1] !== 0x4b,
      "Invalid native package signature",
    );
    return {
      kind: "yjs",
      ...(await emit(`payloads/${checksum(content)}.yjs`, content)),
    };
  }
  const files = await readNativeArchive(content);
  const documents = [...files.keys()].filter((name) =>
    name.endsWith(".snapshot.json"),
  );
  assert.equal(
    documents.length,
    1,
    "A native template snapshot requires exactly one page",
  );
  let bytes = files.get(documents[0]);
  const snapshot = JSON.parse(bytes.toString("utf8"));
  assert(
    Array.isArray(snapshot.blocks)
      ? snapshot.blocks.filter((block) => block.flavour === "myoxus:page")
          .length === 1
      : snapshot.blocks?.flavour === "myoxus:page",
    "Native snapshot requires one page",
  );
  if (Array.isArray(snapshot.blocks)) {
    // Registry portable snapshots may be flat. Lower only their containers to
    // the existing native Transformer tree; authored props/deltas stay exact.
    const blocks = new Map(snapshot.blocks.map((block) => [block.id, block]));
    assert.equal(
      blocks.size,
      snapshot.blocks.length,
      "Duplicate native block identity",
    );
    const root = snapshot.blocks.find(
      (block) => block.flavour === "myoxus:page",
    );
    const visited = new Set();
    const tree = (id, depth = 0) => {
      assert(
        depth <= 256 && !visited.has(id) && blocks.has(id),
        "Invalid native snapshot child graph",
      );
      visited.add(id);
      const block = blocks.get(id);
      return {
        ...block,
        type: "block",
        children: (block.children ?? []).map((child) => tree(child, depth + 1)),
      };
    };
    snapshot.blocks = tree(root.id);
    assert.equal(
      visited.size,
      blocks.size,
      "Unreachable native snapshot blocks",
    );
    snapshot.type = "page";
    snapshot.meta = { createDate: 0, tags: [], ...snapshot.meta };
    bytes = Buffer.from(JSON.stringify(snapshot));
  }
  const assets = [];
  for (const [source, data] of files) {
    if (!source.startsWith("assets/")) continue;
    const extension = path.extname(source).slice(1).toLowerCase();
    const mime =
      {
        webp: "image/webp",
        png: "image/png",
        jpg: "image/jpeg",
        jpeg: "image/jpeg",
        svg: "image/svg+xml",
      }[extension] ?? "application/octet-stream";
    assets.push({
      source,
      mime,
      ...(await emit(`assets/${checksum(data)}.${extension || "bin"}`, data)),
    });
  }
  return {
    kind: "snapshot",
    ...(await emit(`payloads/${checksum(bytes)}.snapshot.json`, bytes)),
    assets,
  };
}

const entries = await Promise.all(
  [...bundles]
    .sort(([a], [b]) => a.localeCompare(b, "en"))
    .map(async ([, { manifest, content, variants }]) => {
      const { localized_contents: _localizedContents, ...metadata } = manifest;
      const defaultLocale = (manifest.locale ?? "und")
        .replaceAll("_", "-")
        .toLowerCase();
      const [defaultPrepared, ...variantEntries] = await Promise.all([
        prepare(content),
        ...[...variants].map(async ([locale, variant]) => [
          locale,
          {
            ...(await prepare(variant.content)),
            title: variant.title,
            description: variant.description,
          },
        ]),
      ]);
      const contents = {
        [defaultLocale]: {
          ...defaultPrepared,
          title: manifest.title,
          description: manifest.description,
        },
        ...Object.fromEntries(variantEntries),
      };
      return { ...metadata, defaultLocale, contents };
    }),
);
// ZIPs remain immutable Registry sources, not offline runtime deliveries.
// Remove only byte-identical generated copies; an unknown override fails closed.
for await (const relative of glob("**/*.zip", { cwd: destination })) {
  assert(!check, `Obsolete generated offline ZIP: ${relative}`);
  assert.equal(
    checksum(await readFile(path.join(destination, relative))),
    checksum(await readFile(path.join(source, relative))),
    "Generated ZIP differs from its retained source",
  );
  await unlink(path.join(destination, relative));
}
// Match the repository formatter so a successful pre-commit hook cannot make
// the next generated-artifact check fail without a content change.
const index = await format(
  JSON.stringify({ retired, onboarding: guides, entries }),
  {
    ...(await resolveConfig(indexPath)),
    filepath: indexPath,
  },
);
if (check)
  assert.equal(
    await readFile(indexPath, "utf8"),
    index,
    "Generated document bundle index drift",
  );
else {
  await mkdir(path.dirname(indexPath), { recursive: true });
  await writeFile(indexPath, index);
}
console.log(
  `${check ? "Verified" : "Generated"} ${entries.length} native bundle assets and a manifest-derived index.`,
);
