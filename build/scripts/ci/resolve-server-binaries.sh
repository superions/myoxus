#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Resolves verified compiled server binaries (myoxus-server, myoxus-cli,
# myoxus-pdf-compiler) for an exact commit SHA and semantic version without
# recompiling Rust whenever verified binaries already exist:
#   1. Persistent runner binary cache (artifacts/<repo>/server-binaries/<sha>)
#   2. Already-published Server OCI image (<registry>/myoxus/myoxus:commit-<sha>
#      or :<version> with verified OCI revision & version labels)
#   3. Optional single-compile fallback via build-server-binaries-docker.sh
#      (only when ALLOW_COMPILE=true; recovery workflows set ALLOW_COMPILE=false).

set -euo pipefail

tools_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
source_root="${SERVER_SOURCE_ROOT:-$tools_root}"

github_sha="${GITHUB_SHA:?GITHUB_SHA is required}"
[[ "$github_sha" =~ ^[0-9a-f]{40}$ ]] || {
  echo "Server binary resolution requires the full 40-char commit SHA (got '$github_sha')" >&2
  exit 2
}

output_dir="${SERVER_BINARIES_DIR:-dist/server-binaries}"
allow_compile="${ALLOW_COMPILE:-false}"
registry="${REGISTRY:-}"
repository="${GITHUB_REPOSITORY:-}"
runner_cache="${CI_RUNNER_CACHE:-/var/cache/ci-runner}"

case "$allow_compile" in
  true|false) ;;
  *)
    echo "ALLOW_COMPILE must be true or false (got '$allow_compile')" >&2
    exit 2
    ;;
esac

if [ -n "${EXPECTED_VERSION:-}" ]; then
  product_version="$EXPECTED_VERSION"
else
  product_version="$(
    cd "$source_root"
    node "$tools_root/build/scripts/release/write-release-identity.mjs" \
      --role server \
      --revision "$github_sha" \
      --print-version
  )"
fi

verify_binary_dir() {
  local dir="$1"
  test -d "$dir" || return 1
  test -f "$dir/SHA256SUMS" || return 1
  test -f "$dir/SOURCE_REVISION" || return 1
  test -f "$dir/SERVER_VERSION" || return 1
  bash "$tools_root/build/scripts/ci/verify-sha256sums.sh" "$dir" >/dev/null 2>&1 || return 1
  local sha ver
  sha="$(tr -d '[:space:]' <"$dir/SOURCE_REVISION")"
  ver="$(tr -d '[:space:]' <"$dir/SERVER_VERSION")"
  [ "$sha" = "$github_sha" ] || return 1
  [ "$ver" = "$product_version" ] || return 1
  for binary in myoxus-server myoxus-cli myoxus-pdf-compiler; do
    test -f "$dir/$binary" || return 1
  done
  return 0
}

stage_persistent_cache() {
  local src="$1"
  [ -n "$repository" ] || return 0
  local cache_parent="${runner_cache}/artifacts/${repository}/server-binaries"
  local cache_target="${cache_parent}/${github_sha}"
  mkdir -p "$cache_parent"
  local tmp_dir
  tmp_dir="$(mktemp -d "${cache_parent}/.staging-${github_sha}.XXXXXX")"
  cp -a "$src"/. "$tmp_dir"/
  for binary in myoxus-server myoxus-cli myoxus-pdf-compiler; do
    chmod 0755 "$tmp_dir/$binary"
  done
  if verify_binary_dir "$tmp_dir"; then
    rm -rf "$cache_target"
    mv "$tmp_dir" "$cache_target"
  else
    rm -rf "$tmp_dir"
    echo "Refusing to cache unverified server binaries for $github_sha" >&2
    return 1
  fi
}

# 1. Persistent runner binary cache (< 1s, zero Docker/Rust).
if [ -n "$repository" ]; then
  cached_dir="${runner_cache}/artifacts/${repository}/server-binaries/${github_sha}"
  if verify_binary_dir "$cached_dir"; then
    bash "$tools_root/build/scripts/ci/prepare-artifact-dir.sh" "$output_dir"
    cp -a "$cached_dir"/. "$output_dir"/
    for binary in myoxus-server myoxus-cli myoxus-pdf-compiler; do
      chmod 0755 "$output_dir/$binary"
    done
    bash "$tools_root/build/scripts/ci/verify-sha256sums.sh" "$output_dir" >/dev/null
    echo "Reused cached server binaries for $product_version ($github_sha) from $cached_dir (zero compilation)."
    exit 0
  fi
fi

# 2. Already-published Server OCI image in the configured registry (~5s, zero Rust compile).
extract_from_oci_image() {
  local image_ref="$1"
  docker pull "$image_ref" >/dev/null 2>&1 || return 1
  local img_rev img_ver
  img_rev="$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$image_ref" 2>/dev/null || true)"
  img_ver="$(docker image inspect --format '{{index .Config.Labels "org.opencontainers.image.version"}}' "$image_ref" 2>/dev/null || true)"
  if [ "$img_rev" != "$github_sha" ] || [ "$img_ver" != "$product_version" ]; then
    echo "Skipping OCI image $image_ref: labels revision='$img_rev' version='$img_ver' do not match expected '$github_sha' / '$product_version'" >&2
    return 1
  fi
  bash "$tools_root/build/scripts/ci/prepare-artifact-dir.sh" "$output_dir"
  local container_id=""
  container_id="$(docker create "$image_ref" /__myoxus_binary_extract__)"
  trap 'if [ -n "${container_id:-}" ]; then docker rm -f "$container_id" >/dev/null 2>&1 || true; fi' RETURN
  for binary in myoxus-server myoxus-cli myoxus-pdf-compiler; do
    docker cp "$container_id:/usr/local/bin/$binary" "$output_dir/$binary"
    chmod 0755 "$output_dir/$binary"
  done
  docker rm -f "$container_id" >/dev/null 2>&1 || true
  container_id=""
  printf '%s\n' "$github_sha" >"$output_dir/SOURCE_REVISION"
  printf '%s\n' "$product_version" >"$output_dir/SERVER_VERSION"
  bash "$tools_root/build/scripts/ci/write-sha256sums.sh" "$output_dir"
  bash "$tools_root/build/scripts/ci/verify-sha256sums.sh" "$output_dir" >/dev/null
  stage_persistent_cache "$output_dir"
  echo "Extracted verified server binaries for $product_version ($github_sha) from published OCI image $image_ref (zero compilation)."
  return 0
}

if [ -n "$registry" ] && command -v docker >/dev/null 2>&1; then
  for candidate in \
    "${registry}/myoxus/myoxus:commit-${github_sha}" \
    "${registry}/myoxus/myoxus:${product_version}"; do
    if extract_from_oci_image "$candidate"; then
      exit 0
    fi
  done
fi

# 3. Single-compile fallback (forbidden during no-build recovery).
if [ "$allow_compile" != "true" ]; then
  echo "No cached or published server binaries found for $product_version ($github_sha); recovery will not compile or rebuild containers." >&2
  exit 1
fi

caller_pwd="$(pwd -P)"
(
  cd "$source_root"
  SERVER_BINARIES_DIR="$output_dir" \
  GITHUB_SHA="$github_sha" \
    bash "$tools_root/build/scripts/ci/build-server-binaries-docker.sh"
)
if [ "$source_root" != "$caller_pwd" ] && [ "${output_dir#/}" = "$output_dir" ]; then
  bash "$tools_root/build/scripts/ci/prepare-artifact-dir.sh" "$output_dir"
  cp -a "$source_root/$output_dir"/. "$output_dir"/
fi
stage_persistent_cache "$output_dir"
