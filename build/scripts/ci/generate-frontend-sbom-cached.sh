#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Generates and validates the shared Web+Admin frontend CycloneDX SBOM once per
# commit + source-provenance digest on the runner, avoiding duplicate Yarn
# installs and duplicate SBOM generation across web-frontend and admin-frontend.

set -euo pipefail

if [ $# -ne 3 ]; then
  echo "Usage: $0 <output-cdx-json> <git-revision> <source-provenance-json>" >&2
  exit 2
fi

output_file="$1"
git_revision="$2"
source_provenance="$3"
tools_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
runner_cache="${CI_RUNNER_CACHE:-/var/cache/ci-runner}"
repository="${GITHUB_REPOSITORY:-local}"

[[ "$git_revision" =~ ^[0-9a-f]{40}$ ]] || {
  echo "Expected a full 40-char git revision (got '$git_revision')" >&2
  exit 2
}
test -s "$source_provenance" || {
  echo "Missing source provenance file: $source_provenance" >&2
  exit 1
}

prov_sha="$(sha256sum "$source_provenance" | awk '{ print $1 }')"
cache_dir="${runner_cache}/artifacts/${repository}/frontend-sbom/${git_revision}-${prov_sha:0:16}"
cached_sbom="${cache_dir}/frontend.cdx.json"
lock_file="${runner_cache}/locks/frontend-sbom-${git_revision}.lock"

mkdir -p "$(dirname "$lock_file")" "$(dirname "$output_file")"
exec 9>"$lock_file"
flock 9

if [ -s "$cached_sbom" ]; then
  cp "$cached_sbom" "$output_file"
  echo "Reused validated frontend SBOM from runner cache: $cached_sbom"
  exit 0
fi

yarn install --immutable --mode=skip-build
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
bash "$tools_root/build/scripts/release/generate-sbom.sh" --frontend-only \
  --output "$tmp_dir/frontend.cdx.json" \
  --git-revision "$git_revision" \
  --source-provenance "$source_provenance"
bash "$tools_root/build/scripts/release/validate-sbom.sh" "$tmp_dir/frontend.cdx.json"

mkdir -p "$cache_dir"
cp "$tmp_dir/frontend.cdx.json" "$cached_sbom.tmp"
mv "$cached_sbom.tmp" "$cached_sbom"
cp "$cached_sbom" "$output_file"
echo "Generated, validated and cached frontend SBOM: $cached_sbom"
