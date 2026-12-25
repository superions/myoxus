#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail

# One qualified source projection per immutable build, shared by both OCI jobs.
# This lock covers metadata publication only, never compilation or packaging.
revision="${SOURCE_REVISION:-${GITHUB_SHA:?}}"
if [ -n "${SOURCE_TAG:-}" ]; then
  git fetch origin "refs/tags/$SOURCE_TAG:refs/tags/$SOURCE_TAG"
  revision="$(git rev-list -n 1 "$SOURCE_TAG")"
fi
version="${SOURCE_VERSION:-$(node -p 'require("./package.json").version')}"
[[ "$revision" =~ ^[0-9a-f]{40}$ && "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]
root="${CI_RUNNER_CACHE:-/var/cache/ci-runner}/artifacts/${GITHUB_REPOSITORY:?}/public-source"
mkdir -p "$root"
exec 9>"$root/.lock"
flock 9
candidate="$root/$revision"
report="$candidate/source-correspondence.json"
rolling_revision=""
if [[ -s "$root/rolling-source" ]]; then
  read -r rolling_revision _ <"$root/rolling-source"
fi
# Older or divergent releases may reuse existing provenance without updating main,
# or publish an audited tag-scoped public source snapshot when SOURCE_TARGET_TAG is set.
recovery_only=false
use_target_tag=""
if [[ -n "${SOURCE_TAG:-}" ]]; then
  recovery_only=true
elif [[ -n "$rolling_revision" && "$rolling_revision" != "$revision" && ! -f "$report" ]]; then
  if [[ "$(git rev-parse --is-shallow-repository)" == true ]]; then
    # Most releases advance wip by only a handful of commits; deepen incrementally
    # before paying for a full repository unshallow.
    git fetch --no-tags --deepen=50 origin wip || true
    if ! git cat-file -e "${rolling_revision}^{commit}" 2>/dev/null; then
      git fetch --no-tags --unshallow origin wip
    fi
  fi
  if ! git merge-base --is-ancestor "$rolling_revision" "$revision"; then
    recovery_only=true
  fi
fi
if [[ "$recovery_only" == true && ! -f "$report" ]]; then
  # Recovery must never roll public main back to an older source snapshot.
  mkdir -p "$candidate"
  if curl --fail --silent --show-error --max-time 30 \
    "https://git.blume29.de/api/packages/myoxus/generic/myoxus-source/$version-$revision/source-correspondence.json" -o "$report.tmp" 2>/dev/null; then
    node --input-type=module - "$report.tmp" "$revision" <<'JS'
import {readSourceProvenance} from './build/scripts/release/source-correspondence.mjs';
readSourceProvenance(process.argv[2], process.argv[3]);
JS
    mv "$report.tmp" "$report"
  else
    rm -f "$report.tmp"
    if [[ -n "${SOURCE_TARGET_TAG:-}" ]]; then
      # Independent release trains (such as desktop clients) may publish source
      # correspondence for an older revision on an immutable tag without touching main.
      use_target_tag="$SOURCE_TARGET_TAG"
    else
      echo "No published source correspondence for this older or divergent revision." >&2
      exit 1
    fi
  fi
fi
if [ ! -f "$report" ]; then
  parent="$(git ls-remote https://github.com/superions/myoxus.git refs/heads/main | cut -f1)"
  if [ ! -f "$candidate/candidate-identities.txt" ]; then
    if [ -d "$candidate" ]; then
      mv "$candidate" "$(mktemp -d "$root/.incomplete-$revision.XXXXXX")/preparation"
    fi
    prepare_args=(--revision "$revision" --expected-parent "$parent" --workdir "$candidate")
    if [[ -n "$use_target_tag" ]]; then
      prepare_args+=(--target-tag "$use_target_tag")
    elif [[ -n "$rolling_revision" ]]; then
      prepare_args+=(--previous-source "$rolling_revision")
    fi
    MYOXUS_AUTO_REFRESH_INVENTORIES=true \
      build/scripts/release/publish-github-mirror.sh prepare "${prepare_args[@]}"
  fi
  # Values are produced by the existing helper and validated again by publish.
  source "$candidate/candidate-identities.txt"
  if [[ -n "$use_target_tag" ]]; then
    if [ "$(git ls-remote https://github.com/superions/myoxus.git "refs/tags/$use_target_tag" | awk '{print $1}')" != "$candidate_commit" ]; then
      build/scripts/release/publish-github-mirror.sh publish --source-only --target-tag "$use_target_tag" \
        --workdir "$candidate" \
        --expected-source "$source_revision" --expected-parent "$public_parent" \
        --expected-commit "$candidate_commit" --expected-tree "$candidate_tree" \
        --expected-archive-sha256 "$archive_sha256" --expected-manifest-sha256 "$manifest_sha256" \
        --expected-settings-sha256 "$settings_sha256"
    fi
  else
    if [ "$(git ls-remote https://github.com/superions/myoxus.git refs/heads/main | cut -f1)" != "$candidate_commit" ]; then
      # Automated release workflows keep repository administration settings owned
      # by the manual publisher so CI credentials never require administration:write.
      build/scripts/release/publish-github-mirror.sh publish --source-only --workdir "$candidate" \
        --expected-source "$source_revision" --expected-parent "$public_parent" \
        --expected-commit "$candidate_commit" --expected-tree "$candidate_tree" \
        --expected-archive-sha256 "$archive_sha256" --expected-manifest-sha256 "$manifest_sha256" \
        --expected-settings-sha256 "$settings_sha256"
    fi
    printf '%s %s\n' "$revision" "$candidate_commit" >"$candidate/rolling-source"
    mv "$candidate/rolling-source" "$root/rolling-source"
  fi
  node --input-type=module - "$candidate" "$revision" <<'JS'
import fs from 'node:fs';
import {validatePublicSource} from './build/scripts/release/source-correspondence.mjs';
const [dir, revision] = process.argv.slice(2);
const ids = Object.fromEntries(fs.readFileSync(`${dir}/candidate-identities.txt`, 'utf8').trim().split('\n').map(l => l.split('=')));
const publicSource = validatePublicSource(revision, {repository:'https://github.com/superions/myoxus', commit:ids.candidate_commit, tree:ids.candidate_tree});
const inventoryPolicyRevision = process.env.MYOXUS_SOURCE_INVENTORY_POLICY_REVISION;
fs.writeFileSync(`${dir}/source-correspondence.json`, JSON.stringify({schemaVersion:1,revision,publicSource,...(inventoryPolicyRevision ? {inventoryPolicyRevision} : {})},null,2)+'\n');
JS
fi
url="https://git.blume29.de/api/packages/myoxus/generic/myoxus-source/$version-$revision/source-correspondence.json"
sha="$(sha256sum "$report" | cut -d' ' -f1)"
if ! curl --fail --silent --show-error --max-time 30 "$url" -o "$candidate/published-correspondence.json"; then
  node -e 'const e=process.env; const auth=e.FORGEJO_PACKAGE_USER && e.FORGEJO_PACKAGE_PASSWORD ? "Basic "+Buffer.from(e.FORGEJO_PACKAGE_USER+":"+e.FORGEJO_PACKAGE_PASSWORD).toString("base64") : "token "+e.FORGEJO_PACKAGE_TOKEN; process.stdout.write("header = \"Authorization: "+auth+"\"\n")' |
    curl --config - --fail --silent --show-error --max-time 60 --upload-file "$report" "$url"
  curl --fail --silent --show-error --max-time 30 "$url" -o "$candidate/published-correspondence.json"
fi
test "$(sha256sum "$candidate/published-correspondence.json" | cut -d' ' -f1)" = "$sha"
# Compact the 4.2 GiB transient export/extraction trees immediately after
# publishing source correspondence, retaining only the metadata and the 7 tiny
# legal/plugin files read by assemble-github-release-input.mjs.
rm -rf -- "$candidate/source-export.tar" "$candidate/extracted"
if [ -d "$candidate/snapshot" ]; then
  compact_snap="$(mktemp -d "$candidate/.snapshot-compact.XXXXXX")"
  for rel in \
    LICENSE \
    client/REUSE.toml \
    client/provenance/components.json \
    client/provenance/LICENSE-UPSTREAM-MIT.txt \
    virgultum/provenance/licenses.json \
    plugins/myoxus/plugin.json \
    plugins/codex/plugin.json; do
    if [ -f "$candidate/snapshot/$rel" ]; then
      mkdir -p "$compact_snap/$(dirname "$rel")"
      cp -p "$candidate/snapshot/$rel" "$compact_snap/$rel"
    fi
  done
  rm -rf -- "$candidate/snapshot"
  mv "$compact_snap" "$candidate/snapshot"
fi
{
  echo "source_url=$url"
  echo "source_sha256=$sha"
} >>"${GITHUB_OUTPUT:?}"
