#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
source "$REPO_ROOT/build/scripts/server/require-runtime-profile.sh" verify-build
OUTPUT_DIR="${MYOXUS_FRONTEND_ASSET_ROOT:-$REPO_ROOT/build/server/runtime-frontends/current}"
WEB_IMAGE="${MYOXUS_LOCAL_WEB_IMAGE:-myoxus-web-frontend:local}"
ADMIN_IMAGE="${MYOXUS_LOCAL_ADMIN_IMAGE:-myoxus-admin-frontend:local}"
REVISION=localdev
if [ -z "$(git -C "$REPO_ROOT" status --porcelain 2>/dev/null)" ]; then
  REVISION="$(git -C "$REPO_ROOT" rev-parse HEAD 2>/dev/null || printf localdev)"
fi
CLIENT_VERSION="$(
  node "$REPO_ROOT/build/scripts/release/write-release-identity.mjs" \
    --repo "$REPO_ROOT" \
    --role web \
    --revision "$REVISION" \
    --print-version
)"
BUILD_FLAGS=()
MIN_FREE_GIB="${MYOXUS_MIN_BUILD_FREE_GIB:-4}"
MAX_INODE_PCT="${MYOXUS_MAX_BUILD_INODE_PCT:-95}"
LOCAL_IMAGE_KEEP="${MYOXUS_LOCAL_FRONTEND_IMAGE_KEEP:-2}"

if [ "${1:-}" = "--no-cache" ]; then
  BUILD_FLAGS+=(--no-cache)
  shift
fi
if [ "$#" -ne 0 ]; then
  echo "Usage: $0 [--no-cache]" >&2
  exit 2
fi

case "$MIN_FREE_GIB" in
  ''|*[!0-9]*) echo "[FAIL] MYOXUS_MIN_BUILD_FREE_GIB must be a non-negative integer: $MIN_FREE_GIB" >&2; exit 2 ;;
esac
case "$MAX_INODE_PCT" in
  ''|*[!0-9]*) echo "[FAIL] MYOXUS_MAX_BUILD_INODE_PCT must be an integer 0..100: $MAX_INODE_PCT" >&2; exit 2 ;;
esac
case "$LOCAL_IMAGE_KEEP" in
  ''|*[!0-9]*) echo "[FAIL] MYOXUS_LOCAL_FRONTEND_IMAGE_KEEP must be a non-negative integer: $LOCAL_IMAGE_KEEP" >&2; exit 2 ;;
esac

# Fail before invoking root-owned dockerd when non-root free disk space or
# inode headroom is already dangerously low; otherwise dockerd can consume
# root-reserved ext4 blocks and drive host processes into ENOSPC.
check_filesystem_headroom() {
  local probe="$1"
  local label="$2"
  while [ ! -e "$probe" ] || [ ! -r "$probe" ]; do
    local parent
    parent="$(dirname "$probe")"
    [ "$parent" != "$probe" ] || break
    probe="$parent"
  done
  [ -r "$probe" ] || return 0

  if [ "$MIN_FREE_GIB" -gt 0 ]; then
    local avail_kib min_kib avail_gib
    avail_kib="$(df -Pk "$probe" | awk 'NR==2 {print $4}')"
    min_kib="$((MIN_FREE_GIB * 1024 * 1024))"
    if [ -n "$avail_kib" ] && [ "$avail_kib" -lt "$min_kib" ]; then
      avail_gib="$((avail_kib / 1024 / 1024))"
      echo "[FAIL] insufficient free disk space for $label ($probe): ~${avail_gib} GiB available, need at least ${MIN_FREE_GIB} GiB (run myoxus-housekeeping or override MYOXUS_MIN_BUILD_FREE_GIB)" >&2
      exit 1
    fi
  fi

  if [ "$MAX_INODE_PCT" -gt 0 ] && [ "$MAX_INODE_PCT" -lt 100 ]; then
    local iuse_pct
    iuse_pct="$(df -Pi "$probe" 2>/dev/null | awk 'NR==1 {for (i=1; i<=NF; i++) if ($i=="IUse%" || $i=="%iused") col=i} NR==2 && col {gsub(/%/, "", $col); if ($col ~ /^[0-9]+$/) print $col}')"
    if [ -n "$iuse_pct" ] && [ "$iuse_pct" -ge "$MAX_INODE_PCT" ]; then
      echo "[FAIL] insufficient free inodes for $label ($probe): ${iuse_pct}% used, limit is ${MAX_INODE_PCT}% (run myoxus-housekeeping or override MYOXUS_MAX_BUILD_INODE_PCT)" >&2
      exit 1
    fi
  fi
}

check_filesystem_headroom "$REPO_ROOT" "checkout"
check_filesystem_headroom "$OUTPUT_DIR" "frontend output"
DOCKER_ROOT_DIR="$(docker info --format '{{.DockerRootDir}}' 2>/dev/null || true)"
if [ -n "$DOCKER_ROOT_DIR" ]; then
  check_filesystem_headroom "$DOCKER_ROOT_DIR" "Docker storage"
fi

# Retain only the newest commit-SHA local artifact tags in isolated dev mode
# so repeated visual-QA rebuilds do not accumulate dozens of unreferenced
# ~1 GB images. Maintenance profiles keep all prior recovery images intact.
prune_older_local_sha_images() {
  local repo="$1"
  local keep_ref="$2"
  [ "${MYOXUS_RUNTIME_MODE:-isolated}" != "maintenance" ] || return 0
  [ "$LOCAL_IMAGE_KEEP" -gt 0 ] || return 0

  local kept=1
  local ref
  while IFS= read -r ref; do
    [ -n "$ref" ] || continue
    [ "$ref" != "$keep_ref" ] || continue
    case "${ref#*:}" in
      *[!0-9a-f]*) continue ;;
      *) [ "${#ref}" -eq "$(( ${#repo} + 1 + 40 ))" ] || continue ;;
    esac
    if [ "$kept" -lt "$LOCAL_IMAGE_KEEP" ]; then
      kept="$((kept + 1))"
      continue
    fi
    docker image rm "$ref" >/dev/null 2>&1 || true
  done < <(
    docker images --format '{{.Repository}}:{{.Tag}}' "$repo" 2>/dev/null || true
  )
}

build_artifact() {
  local dockerfile="$1"
  local image="$2"
  echo "[INFO] building static OCI artifact $image"
  if [ "${#BUILD_FLAGS[@]}" -gt 0 ]; then
    docker build \
      "${BUILD_FLAGS[@]}" \
      --build-arg "GITHUB_SHA=$REVISION" \
      --build-arg "MYOXUS_CLIENT_VERSION=$CLIENT_VERSION" \
      --file "$REPO_ROOT/$dockerfile" \
      --tag "$image" \
      "$REPO_ROOT"
  else
    docker build \
      --build-arg "GITHUB_SHA=$REVISION" \
      --build-arg "MYOXUS_CLIENT_VERSION=$CLIENT_VERSION" \
      --file "$REPO_ROOT/$dockerfile" \
      --tag "$image" \
      "$REPO_ROOT"
  fi
}

build_artifact build/web/Dockerfile "$WEB_IMAGE"
build_artifact build/admin/Dockerfile "$ADMIN_IMAGE"

"$REPO_ROOT/build/scripts/frontends/materialize-static-artifacts.sh" \
  --web-image "$WEB_IMAGE" \
  --admin-image "$ADMIN_IMAGE" \
  --output "$OUTPUT_DIR" \
  --runtime-style-dir "$MYOXUS_STYLE_HOST_DIR"

prune_older_local_sha_images "myoxus-web-frontend" "$WEB_IMAGE"
prune_older_local_sha_images "myoxus-admin-frontend" "$ADMIN_IMAGE"

echo "[PASS] local frontend artifacts are ready at $OUTPUT_DIR"
