#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Builds the three shipped Linux x64 server binaries once in the canonical
# Debian 13 Rust builder stage of build/server/Dockerfile, sharing the same
# BuildKit Cargo cache mount as OCI builds without building or pushing an image.

set -euo pipefail

tools_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
if [ -n "${CONTAINER_SOURCE_ROOT:-}" ]; then
  cd "$CONTAINER_SOURCE_ROOT"
fi

github_sha="${GITHUB_SHA:?GITHUB_SHA is required}"
[[ "$github_sha" =~ ^[0-9a-f]{40}$ ]] || {
  echo "Server binary builds require the full checked-out commit SHA" >&2
  exit 2
}

output_dir="${SERVER_BINARIES_DIR:-dist/server-binaries}"
dockerfile="${DOCKERFILE:-build/server/Dockerfile}"

product_version="$(
  node "$tools_root/build/scripts/release/write-release-identity.mjs" \
    --role server \
    --revision "$github_sha" \
    --print-version
)"

bash "$tools_root/build/scripts/ci/prepare-artifact-dir.sh" "$output_dir"

runner_cache="${CI_RUNNER_CACHE:-/var/cache/ci-runner}"
cache_lock="${runner_cache}/locks/container-build.lock"
artifact_lock="${runner_cache}/locks/container-server.lock"
mkdir -p "$(dirname "$cache_lock")"

# Share both the per-artifact lock and the two-slot runner build budget with
# container builds so heavy Cargo compilations never race on the same host.
exec 8>"$artifact_lock"
flock 8
exec 9>"$cache_lock"
echo "Waiting for a runner server-build slot (maximum two builds)"
flock -s 9
while :; do
  for build_slot in 1 2; do
    exec 10>"${runner_cache}/locks/container-build-slot-${build_slot}.lock"
    if flock -n 10; then
      echo "Acquired runner server-build slot ${build_slot}"
      break 2
    fi
  done
  sleep 1
done

build_args=(
  --pull
  --platform linux/amd64
  --file "$dockerfile"
  --target server-binaries
  --build-arg "MYOXUS_SERVER_VERSION=${product_version}"
  --output "type=local,dest=${output_dir}"
)
if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
  build_args+=(--build-arg "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}")
fi

docker buildx build "${build_args[@]}" .

flock -u 10
flock -u 9

for binary in myoxus-server myoxus-cli myoxus-pdf-compiler; do
  test -f "$output_dir/$binary" || {
    echo "Missing exported server binary: $output_dir/$binary" >&2
    exit 1
  }
  chmod 0755 "$output_dir/$binary"
done

# Keep metadata files non-hidden so actions/upload-artifact includes them by default.
printf '%s\n' "$github_sha" >"$output_dir/SOURCE_REVISION"
printf '%s\n' "$product_version" >"$output_dir/SERVER_VERSION"
bash "$tools_root/build/scripts/ci/write-sha256sums.sh" "$output_dir"
bash "$tools_root/build/scripts/ci/verify-sha256sums.sh" "$output_dir" >/dev/null

echo "Compiled and verified server binaries for $product_version ($github_sha) in $output_dir"
