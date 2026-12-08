#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
CONTAINER_RELEASE="$REPO_ROOT/build/scripts/release/release-containers.sh"
CLIENT_RELEASE="$REPO_ROOT/build/scripts/release/release-clients.sh"

usage() {
  cat <<'EOF'
Usage:
  build/scripts/release/release.sh server [version] [all|containers|packages|deb|rpm]
  build/scripts/release/release.sh containers [version]
  build/scripts/release/release.sh packages [version] [packages|deb|rpm]
  build/scripts/release/release.sh clients [version] [clients|linux|windows|macos]
  build/scripts/release/release.sh recover-packages <version> [packages|deb|rpm]
  build/scripts/release/release.sh verify-server <version> [all|containers|packages|deb|rpm]
  build/scripts/release/release.sh verify-containers <version>
  build/scripts/release/release.sh verify-clients <version> [clients|linux|windows|macos]

Commands:
  server             Publish and verify the selected server/frontend target
                     (default: all = OCI containers + agent plugins + DEB + RPM,
                     compiled once). Without a version, allocate the next patch.
  containers         Shortcut for `server [version] containers`: publish and
                     verify only Server/Web/Admin OCI images + agent plugins.
  packages           Shortcut for `server [version] packages|deb|rpm`: publish
                     and verify only native Linux server packages (no containers).
  clients            Update and check desktop dependencies in Forgejo, publish
                     one desktop source tag from the resulting commit, then
                     dispatch, wait for and verify Linux, Windows and macOS.
                     Without a version, select the next unused desktop patch.
  recover-packages   Recover DEB/RPM for an existing release tag from already
                     built binaries without rebuilding containers or compiling.
  verify-server      Verify existing server/frontend release outputs for the
                     selected target (default: all).
  verify-containers  Verify existing Server/Web/Admin OCI images.
  verify-clients     Verify existing selected client releases.

Server/container and desktop client releases are intentionally separate
commands. Product builds and test suites run only in Forgejo; this script only
delegates release orchestration. Successful stable publications converge in the
metadata-only public distribution overview without copying or rebuilding
artifacts.
EOF
}

validate_version() {
  [[ "$1" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || {
    echo "Release failed: version must be a complete semantic version, got '$1'" >&2
    exit 1
  }
}

is_server_target() {
  case "$1" in
    all|containers|packages|deb|rpm) return 0 ;;
    *) return 1 ;;
  esac
}

is_package_target() {
  case "$1" in
    packages|deb|rpm) return 0 ;;
    *) return 1 ;;
  esac
}

main() {
  local command="${1:-}"
  local arg2="${2:-}"
  local arg3="${3:-}"
  if [[ "$command" = -h || "$command" = --help ]]; then
    usage
    return
  fi
  test -n "$command" && test "$#" -le 3 || {
    usage
    exit 2
  }
  cd "$REPO_ROOT"

  case "$command" in
    server)
      local version=""
      local target="all"
      if [ "$#" -eq 2 ]; then
        if is_server_target "$arg2"; then
          target="$arg2"
        else
          version="$arg2"
        fi
      elif [ "$#" -eq 3 ]; then
        version="$arg2"
        target="$arg3"
        is_server_target "$target" || { usage; exit 2; }
      fi
      if test -n "$version"; then validate_version "$version"; fi
      if test -n "$version"; then
        "$CONTAINER_RELEASE" release "$version" --target "$target"
      else
        "$CONTAINER_RELEASE" release --target "$target"
      fi
      ;;
    containers)
      test "$#" -le 2 || { usage; exit 2; }
      if test -n "$arg2"; then
        validate_version "$arg2"
        "$CONTAINER_RELEASE" release "$arg2" --target containers
      else
        "$CONTAINER_RELEASE" release --target containers
      fi
      ;;
    packages)
      local version=""
      local target="packages"
      if [ "$#" -eq 2 ]; then
        if is_package_target "$arg2"; then
          target="$arg2"
        else
          version="$arg2"
        fi
      elif [ "$#" -eq 3 ]; then
        version="$arg2"
        target="$arg3"
        is_package_target "$target" || { usage; exit 2; }
      fi
      if test -n "$version"; then
        validate_version "$version"
        "$CONTAINER_RELEASE" release "$version" --target "$target"
      else
        "$CONTAINER_RELEASE" release --target "$target"
      fi
      ;;
    clients)
      local version="$arg2"
      local scope="${arg3:-clients}"
      if test -n "$version"; then validate_version "$version"; fi
      "$CLIENT_RELEASE" release "$version" "$scope"
      ;;
    recover-packages)
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local target="${arg3:-packages}"
      is_package_target "$target" || { usage; exit 2; }
      "$CONTAINER_RELEASE" recover-packages "$arg2" --target "$target"
      ;;
    verify-server)
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local target="${arg3:-all}"
      is_server_target "$target" || { usage; exit 2; }
      "$CONTAINER_RELEASE" verify "$arg2" --target "$target"
      ;;
    verify-containers)
      test "$#" -eq 2 || { usage; exit 2; }
      validate_version "$arg2"
      "$CONTAINER_RELEASE" verify "$arg2" --target containers
      ;;
    verify-clients)
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local scope="${arg3:-clients}"
      "$CLIENT_RELEASE" verify "$arg2" "$scope"
      ;;
    *)
      usage
      exit 2
      ;;
  esac
}

main "$@"
