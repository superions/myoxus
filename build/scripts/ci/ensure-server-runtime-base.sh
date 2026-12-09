#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Ensures a fresh, Grype-verified hardened server-runtime base layer exists in
# the runner's BuildKit cache BEFORE server compilation or container assembly.
#
# Modes:
#   --refresh              Force pulling upstream Distroless + Debian 13 updates,
#                          building target server-runtime, scanning with Grype,
#                          and recording the verified stamp on success.
#   --max-age-hours <N>    Reuse an existing verified stamp when younger than N
#                          hours and matching both the Dockerfile runtime recipe
#                          and current Grype DB (default: 18).
#   --stamp-output <path>  Write the verified RUNTIME_REFRESH_STAMP value to file.
#   --report-dir <dir>     Write Grype scan output to <dir> when refreshing
#                          (default: dist/container-security/runtime).

set -euo pipefail

tools_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
dockerfile="${DOCKERFILE:-build/server/Dockerfile}"
runner_cache="${CI_RUNNER_CACHE:-/var/cache/ci-runner}"
force_refresh=false
max_age_hours=18
stamp_output=""
report_dir="dist/container-security/runtime"

while [ $# -gt 0 ]; do
  case "$1" in
    --refresh) force_refresh=true ;;
    --max-age-hours) max_age_hours="${2:?--max-age-hours requires an integer}"; shift ;;
    --stamp-output) stamp_output="${2:?--stamp-output requires a path}"; shift ;;
    --report-dir) report_dir="${2:?--report-dir requires a directory}"; shift ;;
    *) echo "Unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

case "$max_age_hours" in
  ''|*[!0-9]*)
    echo "--max-age-hours must be a non-negative integer (got '$max_age_hours')" >&2
    exit 2
    ;;
esac

test -f "$dockerfile" || { echo "Missing Dockerfile: $dockerfile" >&2; exit 1; }

# Hash only the base/runtime portion of build/server/Dockerfile (before builder-base)
# so Rust/application recipe edits never force an unnecessary OS base rebuild.
runtime_recipe_sha="$(
  awk '/^FROM rust:/ { exit } { print }' "$dockerfile" | sha256sum | awk '{ print $1 }'
)"

grype_db_meta=""
for candidate_meta in \
  "${runner_cache}/grype/6/import.json" \
  "${runner_cache}/grype/6/metadata.json"; do
  if [ -f "$candidate_meta" ]; then
    grype_db_meta="$candidate_meta"
    break
  fi
done
grype_db_stamp="none"
if [ -n "$grype_db_meta" ]; then
  grype_db_stamp="$(sha256sum "$grype_db_meta" | awk '{ print $1 }')"
fi

state_dir="${runner_cache}/server-runtime"
receipt_file="${state_dir}/trixie.json"
build_compat_lock="${runner_cache}/locks/container-build.lock"
lock_file="${runner_cache}/locks/server-runtime-base.lock"
mkdir -p "$state_dir" "$(dirname "$lock_file")"

# Shared compatibility lock prevents runner-maintenance from pruning BuildKit
# while the runtime base is being refreshed; compatible with build-container-image.sh.
exec 7>"$build_compat_lock"
flock -s 7
exec 9>"$lock_file"
flock 9

if [ "$force_refresh" = false ] && [ -f "$receipt_file" ]; then
  reuse_stamp="$(
    node - "$receipt_file" "$runtime_recipe_sha" "$grype_db_stamp" "$max_age_hours" <<'NODE'
const fs = require("node:fs");
const [receiptPath, recipeSha, grypeStamp, maxAgeHoursRaw] = process.argv.slice(2);
try {
  const data = JSON.parse(fs.readFileSync(receiptPath, "utf8"));
  const maxAgeMs = Number(maxAgeHoursRaw) * 3600 * 1000;
  const verifiedAt = Date.parse(data.verifiedAt ?? "");
  if (
    typeof data.stamp === "string" &&
    /^[A-Za-z0-9._-]+$/.test(data.stamp) &&
    data.dockerfileSha256 === recipeSha &&
    data.grypeDbStamp === grypeStamp &&
    Number.isFinite(verifiedAt) &&
    Date.now() - verifiedAt <= maxAgeMs
  ) {
    process.stdout.write(data.stamp);
  }
} catch {
  // Corrupt or older receipt triggers a clean refresh.
}
NODE
  )"
  if [ -n "$reuse_stamp" ]; then
    echo "Reusing pre-verified server-runtime base (stamp=${reuse_stamp}, recipe=${runtime_recipe_sha:0:12})"
    if [ -n "$stamp_output" ]; then
      mkdir -p "$(dirname "$stamp_output")"
      printf '%s\n' "$reuse_stamp" >"$stamp_output"
    fi
    exit 0
  fi
fi

stamp="$(date -u +%Y%m%dT%H%M%SZ)-$$"
runtime_image="myoxus-runtime-check:${stamp}"
cleanup() {
  docker image rm "$runtime_image" >/dev/null 2>&1 || true
}
trap cleanup EXIT

echo "Refreshing and Grype-scanning hardened server-runtime base (stamp=${stamp})"
docker buildx build \
  --pull \
  --platform linux/amd64 \
  --file "$dockerfile" \
  --target server-runtime \
  --no-cache-filter runtime-files,server-runtime \
  --build-arg "RUNTIME_REFRESH_STAMP=${stamp}" \
  --tag "$runtime_image" \
  --load \
  .

bash "$tools_root/build/scripts/ci/scan-server-dependencies.sh" \
  "$runtime_image" "$report_dir" --image

# Re-read Grype metadata in case scan-server-dependencies updated the DB.
for candidate_meta in \
  "${runner_cache}/grype/6/import.json" \
  "${runner_cache}/grype/6/metadata.json"; do
  if [ -f "$candidate_meta" ]; then
    grype_db_stamp="$(sha256sum "$candidate_meta" | awk '{ print $1 }')"
    break
  fi
done

verified_at="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
node - "$receipt_file.tmp" "$stamp" "$runtime_recipe_sha" "$grype_db_stamp" "$verified_at" <<'NODE'
const fs = require("node:fs");
const [out, stamp, dockerfileSha256, grypeDbStamp, verifiedAt] = process.argv.slice(2);
fs.writeFileSync(
  out,
  `${JSON.stringify({ schemaVersion: 1, stamp, dockerfileSha256, grypeDbStamp, verifiedAt }, null, 2)}\n`,
);
NODE
mv "$receipt_file.tmp" "$receipt_file"

if [ -n "$stamp_output" ]; then
  mkdir -p "$(dirname "$stamp_output")"
  printf '%s\n' "$stamp" >"$stamp_output"
fi

echo "Verified and cached server-runtime base (stamp=${stamp}, verified=${verified_at})"
