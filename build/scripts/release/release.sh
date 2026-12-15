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
  build/scripts/release/release.sh server [version] [all|containers|packages|deb|rpm] [--forgejo-only] [--notes <text>] [--no-wait]
  build/scripts/release/release.sh containers [version] [--forgejo-only] [--notes <text>] [--no-wait]
  build/scripts/release/release.sh packages [version] [packages|deb|rpm] [--no-wait]
  build/scripts/release/release.sh clients [version] [clients|linux|windows|macos] [--forgejo-only] [--notes <text>]
  build/scripts/release/release.sh publish-github <version> [all|containers|deb|rpm] [--notes <text>] [--no-wait]
  build/scripts/release/release.sh publish-github-clients <version> [clients|linux|windows|macos] [--notes <text>]
  build/scripts/release/release.sh recover-packages <version> [packages|deb|rpm] [--no-wait]
  build/scripts/release/release.sh verify-server <version> [all|containers|packages|deb|rpm]
  build/scripts/release/release.sh verify-containers <version>
  build/scripts/release/release.sh verify-clients <version> [clients|linux|windows|macos]

Commands:
  server             End-to-end release in ONE command: auto-refresh provenance,
                     build & verify OCI containers + agent plugins + DEB/RPM
                     (compiled once), AND publish to GitHub Releases & GHCR.
                     Without a version, allocate the next patch. Pass
                     --forgejo-only to skip GitHub/GHCR publication.
  containers         Shortcut for `server [version] containers`: publish and
                     verify Server/Web/Admin OCI images + agent plugins + GHCR.
  packages           Shortcut for `server [version] packages|deb|rpm`: publish
                     and verify only native Linux server packages (no containers).
  clients                 Update and check desktop dependencies in Forgejo, publish
                          one desktop source tag from the resulting commit, build
                          and verify Linux, Windows and macOS, and mirror accepted
                          releases (plus macOS Homebrew Cask) to GitHub unless
                          --forgejo-only is set. Without a version, select the
                          next unused desktop patch.
  publish-github          Publish or retry GitHub Releases & GHCR for an already
                          accepted Forgejo server release without rebuilding.
  publish-github-clients  Mirror already accepted Forgejo desktop platform releases
                          (plus macOS Homebrew Cask) to GitHub without rebuilding.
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
  local -a positional=()
  local -a extra_flags=()
  while (($#)); do
    case "$1" in
      -h|--help)
        usage
        return
        ;;
      --forgejo-only|--no-wait)
        extra_flags+=("$1")
        shift
        ;;
      --notes)
        (($# >= 2)) || { usage; exit 2; }
        extra_flags+=("$1" "$2")
        shift 2
        ;;
      --notes=*)
        extra_flags+=("$1")
        shift
        ;;
      -*)
        usage
        exit 2
        ;;
      *)
        positional+=("$1")
        shift
        ;;
    esac
  done

  local command="${positional[0]:-}"
  local arg2="${positional[1]:-}"
  local arg3="${positional[2]:-}"
  test -n "$command" && test "${#positional[@]}" -le 3 || {
    usage
    exit 2
  }
  cd "$REPO_ROOT"

  case "$command" in
    server)
      local version=""
      local target="all"
      if [ "${#positional[@]}" -eq 2 ]; then
        if is_server_target "$arg2"; then
          target="$arg2"
        else
          version="$arg2"
        fi
      elif [ "${#positional[@]}" -eq 3 ]; then
        version="$arg2"
        target="$arg3"
        is_server_target "$target" || { usage; exit 2; }
      fi
      if test -n "$version"; then validate_version "$version"; fi
      if test -n "$version"; then
        "$CONTAINER_RELEASE" release "$version" --target "$target" ${extra_flags[@]+"${extra_flags[@]}"}
      else
        "$CONTAINER_RELEASE" release --target "$target" ${extra_flags[@]+"${extra_flags[@]}"}
      fi
      ;;
    containers)
      test "${#positional[@]}" -le 2 || { usage; exit 2; }
      if test -n "$arg2"; then
        validate_version "$arg2"
        "$CONTAINER_RELEASE" release "$arg2" --target containers ${extra_flags[@]+"${extra_flags[@]}"}
      else
        "$CONTAINER_RELEASE" release --target containers ${extra_flags[@]+"${extra_flags[@]}"}
      fi
      ;;
    packages)
      local version=""
      local target="packages"
      if [ "${#positional[@]}" -eq 2 ]; then
        if is_package_target "$arg2"; then
          target="$arg2"
        else
          version="$arg2"
        fi
      elif [ "${#positional[@]}" -eq 3 ]; then
        version="$arg2"
        target="$arg3"
        is_package_target "$target" || { usage; exit 2; }
      fi
      if test -n "$version"; then
        validate_version "$version"
        "$CONTAINER_RELEASE" release "$version" --target "$target" ${extra_flags[@]+"${extra_flags[@]}"}
      else
        "$CONTAINER_RELEASE" release --target "$target" ${extra_flags[@]+"${extra_flags[@]}"}
      fi
      ;;
    clients)
      local version="$arg2"
      local scope="${arg3:-clients}"
      if test -n "$version"; then validate_version "$version"; fi
      "$CLIENT_RELEASE" release "$version" "$scope" ${extra_flags[@]+"${extra_flags[@]}"}
      ;;
    publish-github)
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local target="${arg3:-all}"
      case "$target" in
        all|containers|deb|rpm) ;;
        *) usage; exit 2 ;;
      esac
      "$CONTAINER_RELEASE" publish-github "$arg2" --target "$target" ${extra_flags[@]+"${extra_flags[@]}"}
      ;;
    publish-github-clients)
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local scope="${arg3:-clients}"
      "$CLIENT_RELEASE" publish-github "$arg2" "$scope" ${extra_flags[@]+"${extra_flags[@]}"}
      ;;
    recover-packages)
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local target="${arg3:-packages}"
      is_package_target "$target" || { usage; exit 2; }
      "$CONTAINER_RELEASE" recover-packages "$arg2" --target "$target" ${extra_flags[@]+"${extra_flags[@]}"}
      ;;
    verify-server)
      test "${#extra_flags[@]}" -eq 0 || { usage; exit 2; }
      test -n "$arg2" || { usage; exit 2; }
      validate_version "$arg2"
      local target="${arg3:-all}"
      is_server_target "$target" || { usage; exit 2; }
      "$CONTAINER_RELEASE" verify "$arg2" --target "$target"
      ;;
    verify-containers)
      test "${#extra_flags[@]}" -eq 0 || { usage; exit 2; }
      test "${#positional[@]}" -eq 2 || { usage; exit 2; }
      validate_version "$arg2"
      "$CONTAINER_RELEASE" verify "$arg2" --target containers
      ;;
    verify-clients)
      test "${#extra_flags[@]}" -eq 0 || { usage; exit 2; }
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
