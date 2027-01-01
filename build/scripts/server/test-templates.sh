#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Consumer contract for one locked 8-bundle Feature selection, optional bundle
# preservation, and post-activation pruning of retired loose template directories.
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
fixture="$(mktemp -d)"
trap 'rm -rf "$fixture"' EXIT
prepare="$repo/build/scripts/server/prepare-templates.sh"
cp -R "$repo/server/templates" "$fixture/authoring"
native_cli() {
  if [[ -n "${MYOXUS_TEMPLATE_VALIDATOR:-}" ]]; then
    "$MYOXUS_TEMPLATE_VALIDATOR" "$@"
  elif [[ -n "${MYOXUS_TEMPLATE_VALIDATOR_IMAGE:-}" ]]; then
    docker run --rm --user "$(id -u):$(id -g)" --entrypoint /usr/local/bin/myoxus-cli \
      -v "$fixture:$fixture:rw" "$MYOXUS_TEMPLATE_VALIDATOR_IMAGE" "$@"
  else
    echo '[FAIL] native template fixture requires an already-built validator or validator image' >&2
    exit 1
  fi
}
pack_release() {
  local output="$1"
  native_cli templates feature-bundle pack --root "$fixture/authoring" \
    --shipped-manifest features/shipped.yaml --output "$output" --release-base
}
pack_release "$fixture/release-one"
source_dir="$fixture/release-one/templates"
release_manifest="$fixture/release-one/static/features/release.yaml"
seed() { bash "$prepare" --source-dir "$source_dir" --release-manifest "$release_manifest" --output "$fixture/current"; }
# An existing empty destination is an initial install, not an installed catalog.
mkdir "$fixture/current"
seed
[[ -f "$fixture/current/features/catalog.yaml" ]]
[[ ! -e "$fixture/current/features/release.yaml" ]]
for bundled_family in databases assistants documents presentations diagrams workflows pdf mail html; do [[ ! -e "$fixture/current/$bundled_family" ]]; done
node --input-type=module - "$fixture/current/features/catalog.yaml" "$release_manifest" <<'NODE'
import fs from 'node:fs';
import assert from 'node:assert/strict';
import YAML from 'yaml';
const catalog = YAML.parse(fs.readFileSync(process.argv[2], 'utf8'));
const release = YAML.parse(fs.readFileSync(process.argv[3], 'utf8'));
assert.deepEqual(catalog.base, release.base);
assert.deepEqual(catalog.bundles, release.bundles);
assert.equal(catalog.bundles.length, 7, 'multi-bundle initial install must pin all 7 thematic bundles');
NODE
# Idempotent re-run leaves the active catalog intact with zero loose directories.
seed >/dev/null
for bundled_family in databases assistants documents presentations diagrams workflows pdf mail html; do [[ ! -e "$fixture/current/$bundled_family" ]]; done
# Forward native sources remain native. Only this isolated fixture gains versions;
# its current exports advance while retained sources keep their original links.
node --input-type=module - "$fixture/authoring" <<'NODE'
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import assert from 'node:assert/strict';
import YAML from 'yaml';
const root=process.argv[2],manifestPath=path.join(root,'features/base/manifest.yaml');
const manifest=YAML.parse(fs.readFileSync(manifestPath,'utf8'));
const retainedLinks=structuredClone(manifest.links);
for(const [family,collection,id] of [['databases','templates','myoxus.database.blank'],['assistants','packages','myoxus.assistant.project.simple_project']]){
  const catalogPath=path.join(root,family,'catalog.yaml'),catalog=YAML.parse(fs.readFileSync(catalogPath,'utf8'));
  const entry=catalog[collection].find(entry=>entry.id===id),old=entry.definitions.find(ref=>ref.version===entry.current);
  const versions=entry.definitions.map(ref=>{
    assert.match(ref.version,/^\d+\.\d+\.\d+$/,'forward fixture requires stable native versions');
    return ref.version.split('.').map(Number);
  }).sort((a,b)=>a[0]-b[0]||a[1]-b[1]||a[2]-b[2]);
  const [major,minor,patch]=versions.at(-1),next=`${major}.${minor}.${patch+1}`;
  const source=YAML.parseDocument(fs.readFileSync(path.join(root,family,old.path),'utf8'));
  const previous=entry.current;source.set('version',next);
  if(family==='databases')source.set('supported_predecessors',[previous]);else source.get('name').set('en','Fixture forward package');
  const relative=`${id}/${next}.yaml`,bytes=source.toString();
  fs.writeFileSync(path.join(root,family,relative),bytes,{flag:'wx'});entry.current=next;
  entry.definitions.push({...old,version:next,path:relative,sha256:crypto.createHash('sha256').update(bytes).digest('hex')});
  fs.writeFileSync(catalogPath,YAML.stringify(catalog));
  const replace=value=>{if(Array.isArray(value))value.forEach(replace);else if(value&&typeof value==='object'){if(value.component===family&&value.export===`${id}@${previous}`)value.export=`${id}@${next}`;Object.values(value).forEach(replace);}};
  // Self-bindings, document and artwork links belong to each immutable source.
  // Clone only this source's outgoing links; never move retained obligations.
  const nextLinks=manifest.links.filter(link=>link.from.component===family&&link.from.export===`${id}@${previous}`).map(link=>structuredClone(link));
  nextLinks.forEach(replace);manifest.links.push(...nextLinks);
  for(const item of manifest.exports)replace(item.source);
}
assert.deepEqual(manifest.links.slice(0,retainedLinks.length),retainedLinks,'retained source links changed');
manifest.version='1.1.0';fs.writeFileSync(manifestPath,YAML.stringify(manifest));
const diagramsPath=path.join(root,'features/diagrams/manifest.yaml');
const diagrams=YAML.parse(fs.readFileSync(diagramsPath,'utf8'));
diagrams.version='1.0.1';fs.writeFileSync(diagramsPath,YAML.stringify(diagrams));
NODE
pack_release "$fixture/release-two"
source_dir="$fixture/release-two/templates"
release_manifest="$fixture/release-two/static/features/release.yaml"
cp "$fixture/current/features/catalog.yaml" "$fixture/catalog-before.yaml"
next_archive="$source_dir/features/myoxus.features.base/1.1.0.myoxus.zip"
mv "$next_archive" "$fixture/next.zip"
if seed > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] catalog promoted with missing immutable archive' >&2; exit 1
fi
cmp "$fixture/catalog-before.yaml" "$fixture/current/features/catalog.yaml"
mv "$fixture/next.zip" "$next_archive"
# Re-pin only the enclosing fixture delivery, preserving regular ZIP inventory.
# Missing/tampered native updates and changed immutable history must fail native
# preparation before it can replace the installed pointer.
for update_case in missing tampered history; do
  cp -R "$fixture/release-two" "$fixture/update-$update_case"
  node --input-type=module - "$fixture/update-$update_case" "$update_case" <<'NODE'
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import {readZip,writeZip} from './build/scripts/zip-archive.mjs';
import YAML from 'yaml';
const root=process.argv[2],mode=process.argv[3],catalogPath=path.join(root,'templates/features/catalog.yaml');
const catalog=YAML.parse(fs.readFileSync(catalogPath,'utf8'));
const archivePath=path.join(root,'templates/features',catalog.base.id,`${catalog.base.version}.myoxus.zip`);
const archive=await readZip(fs.readFileSync(archivePath));
const text=name=>archive.get(name).data.toString('utf8');
const put=(name,bytes)=>archive.set(name,{data:Buffer.from(bytes),directory:false});
const manifest=YAML.parse(text('manifest.yaml'));
const component=manifest.components.find(component=>component.kind==='databaseCatalog');
const nativeCatalog=YAML.parse(text(component.path));
const entry=nativeCatalog.templates.find(entry=>entry.updates?.length);
if(!entry)throw new Error('actual release has no native Update fixture');
const update=entry.updates[0],prefix=component.path.slice(0,component.path.lastIndexOf('/')+1),updatePath=prefix+update.path;
const hash=bytes=>crypto.createHash('sha256').update(bytes).digest('hex');
if(mode==='missing'){
  archive.delete(updatePath);delete manifest.files[updatePath];
}else{
  const bytes=text(updatePath)+'\n';
  put(updatePath,bytes);manifest.files[updatePath]=hash(bytes);
  if(mode==='history'){
    update.sha256=hash(bytes);
    const catalogBytes=YAML.stringify(nativeCatalog);
    put(component.path,catalogBytes);
    manifest.files[component.path]=hash(catalogBytes);component.sha256=hash(catalogBytes);
  }
}
put('manifest.yaml',YAML.stringify(manifest));
const bytes=await writeZip(archive);
fs.writeFileSync(archivePath,bytes);catalog.base.sha256=hash(bytes);
fs.writeFileSync(catalogPath,YAML.stringify(catalog));
const descriptor=YAML.stringify({formatVersion:1,base:catalog.base,...(catalog.bundles?.length?{bundles:catalog.bundles}:{})});
fs.writeFileSync(path.join(root,'static/features/release.yaml'),descriptor);
fs.writeFileSync(path.join(root,'templates/features/release.yaml'),descriptor);
NODE
  source_dir="$fixture/update-$update_case/templates"
  release_manifest="$fixture/update-$update_case/static/features/release.yaml"
  if seed > "$fixture/update-$update_case.log" 2>&1; then
    echo "[FAIL] catalog promoted with $update_case native Update" >&2; exit 1
  fi
  case "$update_case" in
    missing) grep -Eq 'updates/.*declared native file missing' "$fixture/update-$update_case.log" ;;
    tampered) grep -Eq 'updates/.*SHA-256 mismatch' "$fixture/update-$update_case.log" ;;
    history) grep -Fq 'current provider dropped native update history' "$fixture/update-$update_case.log" ;;
  esac
  cmp "$fixture/catalog-before.yaml" "$fixture/current/features/catalog.yaml"
done
source_dir="$fixture/release-two/templates"
release_manifest="$fixture/release-two/static/features/release.yaml"
# A publisher can lose acknowledgement after the sole activation rename. Its
# nonzero exit must leave a valid new selection, and a normal retry converges.
mkdir "$fixture/after-rename-bin"
cat > "$fixture/after-rename-bin/mv" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
"$MYOXUS_TEST_RENAME_TOOL" "$@"
if [[ "${!#}" == */features/catalog.yaml ]]; then
  echo 'injected failure after Feature catalog rename' >&2
  exit 73
fi
SH
chmod +x "$fixture/after-rename-bin/mv"
if MYOXUS_TEST_RENAME_TOOL="$(command -v mv)" PATH="$fixture/after-rename-bin:$PATH" \
  seed > "$fixture/after-rename.log" 2>&1; then
  echo '[FAIL] injected post-activation failure was not observed' >&2; exit 1
else
  rename_status=$?
fi
[[ "$rename_status" == 73 ]]
grep -q 'injected failure after Feature catalog rename' "$fixture/after-rename.log"
if cmp -s "$fixture/catalog-before.yaml" "$fixture/current/features/catalog.yaml"; then
  echo '[FAIL] post-rename failure did not expose the new active selection' >&2; exit 1
fi
native_cli templates feature-bundle validate-release --root "$fixture/current" \
  --release-manifest "$release_manifest"
cp "$fixture/current/features/catalog.yaml" "$fixture/catalog-after-lost-ack.yaml"
seed > "$fixture/preparation.log"
cmp "$fixture/catalog-after-lost-ack.yaml" "$fixture/current/features/catalog.yaml"
cp "$fixture/current/features/catalog.yaml" "$fixture/catalog-newer.yaml"
cmp "$next_archive" "$fixture/current/features/myoxus.features.base/1.1.0.myoxus.zip"
# Replay refuses a downgrade without replacing the now-active pointer.
source_dir="$fixture/release-one/templates"
release_manifest="$fixture/release-one/static/features/release.yaml"
if seed > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] preparation silently downgraded the installed Feature base' >&2; exit 1
fi
grep -q 'downgrade' "$fixture/rejection.log"
cmp "$fixture/catalog-newer.yaml" "$fixture/current/features/catalog.yaml"
# Downgrading a shipped thematic bundle while keeping base unchanged also fails closed.
cp -R "$fixture/authoring" "$fixture/authoring-downgrade-bundle"
node --input-type=module - "$fixture/authoring-downgrade-bundle/features/diagrams/manifest.yaml" <<'NODE'
import fs from 'node:fs';
import YAML from 'yaml';
const p = process.argv[2];
const doc = YAML.parse(fs.readFileSync(p, 'utf8'));
doc.version = '1.0.0';
fs.writeFileSync(p, YAML.stringify(doc));
NODE
native_cli templates feature-bundle pack --root "$fixture/authoring-downgrade-bundle" \
  --shipped-manifest features/shipped.yaml --output "$fixture/release-bundle-downgrade" --release-base
source_dir="$fixture/release-bundle-downgrade/templates"
release_manifest="$fixture/release-bundle-downgrade/static/features/release.yaml"
if seed > "$fixture/bundle-downgrade.log" 2>&1; then
  echo '[FAIL] preparation silently downgraded a shipped thematic bundle' >&2; exit 1
fi
grep -q 'downgrade' "$fixture/bundle-downgrade.log"
cmp "$fixture/catalog-newer.yaml" "$fixture/current/features/catalog.yaml"

# Real legacy single-base (`bundles: []`) + operator `optional:` -> split multi-bundle in-place upgrade.
cp -R "$repo/server/templates" "$fixture/legacy-authoring"
node --input-type=module - "$fixture/legacy-authoring" <<'NODE'
import fs from 'node:fs';
import path from 'node:path';
import YAML from 'yaml';
const root = process.argv[2];
const basePath = path.join(root, 'features/base/manifest.yaml');
const base = YAML.parse(fs.readFileSync(basePath, 'utf8'));
const diagrams = YAML.parse(fs.readFileSync(path.join(root, 'features/diagrams/manifest.yaml'), 'utf8'));
const presentations = YAML.parse(fs.readFileSync(path.join(root, 'features/presentations/manifest.yaml'), 'utf8'));
const docTemplates = YAML.parse(fs.readFileSync(path.join(root, 'features/document-templates/manifest.yaml'), 'utf8'));
const blocks = YAML.parse(fs.readFileSync(path.join(root, 'features/building-blocks/manifest.yaml'), 'utf8'));
base.version = '1.0.56';
base.capabilities = { ...base.capabilities, presentationTemplate: 1, diagramTemplate: 1 };
for (const b of [blocks, docTemplates, presentations, diagrams]) {
  base.components.push(...b.components);
  base.exports.push(...b.exports);
}
fs.writeFileSync(basePath, YAML.stringify(base));
const optionalSvg = '<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><path d="M0 0L12 8"/></svg>';
fs.mkdirSync(path.join(root, 'features/operator-opt'), { recursive: true });
fs.writeFileSync(path.join(root, 'features/operator-opt/art.svg'), optionalSvg);
fs.writeFileSync(path.join(root, 'features/operator-opt/manifest.yaml'), YAML.stringify({
  formatVersion: 1,
  id: 'example.operator.preserved',
  version: '1.0.0',
  capabilities: { artwork: 1 },
  components: [{
    id: 'artwork.opt',
    kind: 'artwork',
    path: 'features/operator-opt/art.svg',
    artwork: {
      mediaType: 'image/svg+xml',
      width: 12,
      height: 8,
      alternative: { en: 'Opt', de: 'Opt', fr: 'Opt', es: 'Opt' },
      caption: null,
    },
  }],
  links: [],
  exports: [],
}));
NODE
native_cli templates feature-bundle pack --root "$fixture/legacy-authoring" \
  --manifest features/base/manifest.yaml --output "$fixture/legacy-single-base" --release-base
native_cli templates feature-bundle pack --root "$fixture/legacy-authoring" \
  --manifest features/operator-opt/manifest.yaml --output "$fixture/legacy-single-base/templates/features"
node --input-type=module - "$fixture/legacy-single-base/templates/features" <<'NODE'
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import YAML from 'yaml';
const dir = process.argv[2];
const optArchive = path.join(dir, 'example.operator.preserved/1.0.0.myoxus.zip');
const optPin = {
  id: 'example.operator.preserved',
  version: '1.0.0',
  sha256: crypto.createHash('sha256').update(fs.readFileSync(optArchive)).digest('hex'),
};
const catalogPath = path.join(dir, 'catalog.yaml');
const catalog = YAML.parse(fs.readFileSync(catalogPath, 'utf8'));
catalog.optional = [optPin];
fs.writeFileSync(catalogPath, YAML.stringify(catalog));
NODE
mkdir "$fixture/legacy-installed"
bash "$prepare" --source-dir "$fixture/legacy-single-base/templates" \
  --release-manifest "$fixture/legacy-single-base/static/features/release.yaml" \
  --output "$fixture/legacy-installed"
# Simulate leftover loose system template directories from pre-UT10 mounts
# alongside an operator optional bundle. A failing upgrade must preserve them;
# a successful upgrade must prune them only after atomic catalog.yaml activation.
for legacy_dir in mail pdf html presentations diagrams; do
  mkdir -p "$fixture/legacy-installed/$legacy_dir"
  printf 'legacy loose %s\n' "$legacy_dir" > "$fixture/legacy-installed/$legacy_dir/legacy.txt"
done
# Test failed pre-activation upgrade with a missing archive preserves legacy loose dirs.
mv "$fixture/release-two/templates/features/myoxus.features.base/1.1.0.myoxus.zip" "$fixture/legacy-hold.zip"
if bash "$prepare" --source-dir "$fixture/release-two/templates" \
  --release-manifest "$fixture/release-two/static/features/release.yaml" \
  --output "$fixture/legacy-installed" > "$fixture/legacy-missing-upgrade.log" 2>&1; then
  echo '[FAIL] legacy upgrade succeeded with missing release archive' >&2; exit 1
fi
mv "$fixture/legacy-hold.zip" "$fixture/release-two/templates/features/myoxus.features.base/1.1.0.myoxus.zip"
for legacy_dir in mail pdf html presentations diagrams; do
  [[ -f "$fixture/legacy-installed/$legacy_dir/legacy.txt" ]] || {
    echo "[FAIL] failed upgrade pruned legacy directory before activation: $legacy_dir" >&2; exit 1
  }
done
# Now upgrade that legacy single-base + loose-dirs mount in place to the 8-bundle release-two.
bash "$prepare" --source-dir "$fixture/release-two/templates" \
  --release-manifest "$fixture/release-two/static/features/release.yaml" \
  --output "$fixture/legacy-installed"
for legacy_dir in databases assistants documents presentations diagrams workflows pdf mail html; do
  [[ ! -e "$fixture/legacy-installed/$legacy_dir" ]] || {
    echo "[FAIL] legacy loose directory survived successful 8-bundle activation: $legacy_dir" >&2; exit 1
  }
done
node --input-type=module - "$fixture/legacy-installed/features/catalog.yaml" "$fixture/release-two/static/features/release.yaml" <<'NODE'
import fs from 'node:fs';
import assert from 'node:assert/strict';
import YAML from 'yaml';
const catalog = YAML.parse(fs.readFileSync(process.argv[2], 'utf8'));
const release = YAML.parse(fs.readFileSync(process.argv[3], 'utf8'));
assert.deepEqual(catalog.base, release.base);
assert.deepEqual(catalog.bundles, release.bundles);
assert.equal(catalog.bundles.length, 7);
assert.equal(catalog.optional.length, 1);
assert.equal(catalog.optional[0].id, 'example.operator.preserved');
NODE
native_cli templates feature-bundle validate-release --root "$fixture/legacy-installed" \
  --release-manifest "$fixture/release-two/static/features/release.yaml"

# Legacy 5-bundle (base + 4 thematic, pre-UT10) + loose mail/pdf/html + operator optional -> 8-bundle upgrade.
cp -R "$repo/server/templates" "$fixture/legacy-five-authoring"
node --input-type=module - "$fixture/legacy-five-authoring/features/shipped.yaml" <<'NODE'
import fs from 'node:fs';
import YAML from 'yaml';
const p = process.argv[2];
const doc = YAML.parse(fs.readFileSync(p, 'utf8'));
doc.bundles = doc.bundles.filter(
  (rel) => !rel.includes('pdf-templates') && !rel.includes('mail-templates') && !rel.includes('html-templates'),
);
fs.writeFileSync(p, YAML.stringify(doc));
NODE
native_cli templates feature-bundle pack --root "$fixture/legacy-five-authoring" \
  --shipped-manifest features/shipped.yaml --output "$fixture/legacy-five" --release-base
cp "$fixture/legacy-single-base/templates/features/example.operator.preserved/1.0.0.myoxus.zip" \
  "$fixture/legacy-five/templates/features/example.operator.preserved/1.0.0.myoxus.zip" 2>/dev/null || {
    mkdir -p "$fixture/legacy-five/templates/features/example.operator.preserved"
    cp "$fixture/legacy-single-base/templates/features/example.operator.preserved/1.0.0.myoxus.zip" \
      "$fixture/legacy-five/templates/features/example.operator.preserved/1.0.0.myoxus.zip"
  }
node --input-type=module - "$fixture/legacy-five/templates/features" <<'NODE'
import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import YAML from 'yaml';
const dir = process.argv[2];
const optArchive = path.join(dir, 'example.operator.preserved/1.0.0.myoxus.zip');
const optPin = {
  id: 'example.operator.preserved',
  version: '1.0.0',
  sha256: crypto.createHash('sha256').update(fs.readFileSync(optArchive)).digest('hex'),
};
const catalogPath = path.join(dir, 'catalog.yaml');
const catalog = YAML.parse(fs.readFileSync(catalogPath, 'utf8'));
catalog.optional = [optPin];
fs.writeFileSync(catalogPath, YAML.stringify(catalog));
NODE
mkdir "$fixture/legacy-five-installed"
bash "$prepare" --source-dir "$fixture/legacy-five/templates" \
  --release-manifest "$fixture/legacy-five/static/features/release.yaml" \
  --output "$fixture/legacy-five-installed"
for legacy_dir in mail pdf html; do
  mkdir -p "$fixture/legacy-five-installed/$legacy_dir"
  printf 'pre-ut10 loose %s\n' "$legacy_dir" > "$fixture/legacy-five-installed/$legacy_dir/legacy.txt"
done
bash "$prepare" --source-dir "$fixture/release-two/templates" \
  --release-manifest "$fixture/release-two/static/features/release.yaml" \
  --output "$fixture/legacy-five-installed"
for legacy_dir in databases assistants documents presentations diagrams workflows pdf mail html; do
  [[ ! -e "$fixture/legacy-five-installed/$legacy_dir" ]] || {
    echo "[FAIL] legacy 5-bundle upgrade left loose directory behind: $legacy_dir" >&2; exit 1
  }
done
node --input-type=module - "$fixture/legacy-five-installed/features/catalog.yaml" "$fixture/release-two/static/features/release.yaml" <<'NODE'
import fs from 'node:fs';
import assert from 'node:assert/strict';
import YAML from 'yaml';
const catalog = YAML.parse(fs.readFileSync(process.argv[2], 'utf8'));
const release = YAML.parse(fs.readFileSync(process.argv[3], 'utf8'));
assert.deepEqual(catalog.base, release.base);
assert.deepEqual(catalog.bundles, release.bundles);
assert.equal(catalog.bundles.length, 7);
assert.equal(catalog.optional.length, 1);
assert.equal(catalog.optional[0].id, 'example.operator.preserved');
NODE
native_cli templates feature-bundle validate-release --root "$fixture/legacy-five-installed" \
  --release-manifest "$fixture/release-two/static/features/release.yaml"

source_dir="$fixture/release-two/templates"
release_manifest="$fixture/release-two/static/features/release.yaml"
printf tampered >> "$fixture/current/features/myoxus.features.base/1.1.0.myoxus.zip"
if seed > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] different installed immutable bytes accepted' >&2; exit 1
fi
cmp "$fixture/catalog-newer.yaml" "$fixture/current/features/catalog.yaml"
cp "$next_archive" "$fixture/current/features/myoxus.features.base/1.1.0.myoxus.zip"
# Both locked equal publishers converge on the same complete selection.
seed > "$fixture/concurrent-one.log" 2>&1 &
publisher_one=$!
seed > "$fixture/concurrent-two.log" 2>&1 &
publisher_two=$!
wait "$publisher_one"
wait "$publisher_two"
cmp "$fixture/catalog-newer.yaml" "$fixture/current/features/catalog.yaml"
# Nested directory links and escaping file links must never redirect publication.
mkdir "$fixture/escape" "$fixture/symlink"
mkdir -p "$fixture/symlink/features"
ln -s "$fixture/escape" "$fixture/symlink/features/myoxus.features.base"
if bash "$prepare" --source-dir "$source_dir" --release-manifest "$release_manifest" --output "$fixture/symlink" > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] symlinked grandparent was accepted' >&2; exit 1
fi
[[ -z "$(find "$fixture/escape" -type f -print -quit)" ]]
mkdir -p "$fixture/linked-file/features/myoxus.features.base"
ln -s "$source_dir/features/myoxus.features.base/1.1.0.myoxus.zip" "$fixture/linked-file/features/myoxus.features.base/1.1.0.myoxus.zip"
if bash "$prepare" --source-dir "$source_dir" --release-manifest "$release_manifest" --output "$fixture/linked-file" > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] escaping Feature archive symlink was accepted' >&2; exit 1
fi
[[ -L "$fixture/linked-file/features/myoxus.features.base/1.1.0.myoxus.zip" ]]
# Publication must also reject a symlink created concurrently during archive hard-linking.
mkdir "$fixture/bin"
cat > "$fixture/bin/link" <<'SH'
#!/usr/bin/env bash
if [[ "$2" = */features/myoxus.features.base/1.1.0.myoxus.zip ]]; then
  ln -s "$MYOXUS_TEST_LINK_ESCAPE" "$2"
fi
exec "$MYOXUS_TEST_LINK_TOOL" "$@"
SH
chmod +x "$fixture/bin/link"
if MYOXUS_TEST_LINK_TOOL="$(command -v link)" MYOXUS_TEST_LINK_ESCAPE="$fixture/escape" \
  PATH="$fixture/bin:$PATH" bash "$prepare" --source-dir "$source_dir" --release-manifest "$release_manifest" --output "$fixture/concurrent" > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] concurrent destination link was accepted' >&2; exit 1
fi
[[ -L "$fixture/concurrent/features/myoxus.features.base/1.1.0.myoxus.zip" ]]
[[ -z "$(find "$fixture/escape" -type f -print -quit)" ]]
if bash "$prepare" --source-dir "$source_dir" --release-manifest "$release_manifest" --output "$source_dir/output" > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] overlapping source/output was accepted' >&2; exit 1
fi
[[ ! -e "$source_dir/output" ]]
ln -s "$fixture/escape" "$source_dir/foreign"
if bash "$prepare" --source-dir "$source_dir" --release-manifest "$release_manifest" --output "$fixture/rejected-source" > "$fixture/rejection.log" 2>&1; then
  echo '[FAIL] release source symlink was accepted' >&2; exit 1
fi
[[ ! -e "$fixture/rejected-source" ]]
echo '[PASS] Feature pointer, 8-bundle activation, optional preservation, legacy pruning and locked publication'
