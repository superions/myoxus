#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail
if [[ "$MYOXUS_UPDATE_E2E_PLATFORM" == macos ]]; then
  . build/scripts/ci/verify-macos-electron-toolchain.sh x64
  yarn install --immutable
  yarn playwright install chromium
  exec build/scripts/test/run.sh --suite desktop.electron.update-e2e --include-manual --strict
fi
test "$(node -p 'process.versions.node.split(".")[0]')" = 26
df -h "$RUNNER_TEMP" /tmp
action_args=()
# Flatpak's proxy sockets must be private to this session and short
# enough for AF_UNIX, including when the runner has no login session.
export XDG_RUNTIME_DIR="$(mktemp -d /tmp/myoxus-xdg-XXXXXX)"
trap 'rm -rf "$XDG_RUNTIME_DIR"' EXIT
if [ "${CLEANUP_FIXTURE_ONLY:-false}" = true ]; then action_args=(-- --cleanup-only); fi
if [ "$MYOXUS_UPDATE_E2E_BACKEND" != flatpak ]; then
  mapfile -d '' -t manifests < <(find "${MYOXUS_UPDATE_E2E_REUSE_DIR:-dist/electron-native-update}" -name fixture-build.json -type f -print0)
  test "${#manifests[@]}" = 1 || { echo "Expected exactly one native fixture manifest" >&2; exit 1; }
  native_manifest="${manifests[0]}"
  native_root="$(cd "$(dirname "$native_manifest")" && pwd)"
  export MYOXUS_UPDATE_E2E_REUSE_DIR="$native_root"
  export MYOXUS_UPDATE_E2E_PLAYWRIGHT_ROOT="$native_root/runtime"
  exec 9>/var/lib/forgejo-runner/package-maintenance.lock
  flock -w 300 9
  # Previous release-verification probes on the dedicated CI install runners
  # could leave a regular (non-9000.*) Myoxus package behind. Clean only that
  # idle release package under the runner lock; aborted 9000.* N/N+1 fixtures
  # still fail closed and require explicit cleanup_fixture_only.
  if [ "${GITHUB_ACTIONS:-}" = true ] && [ "${CLEANUP_FIXTURE_ONLY:-false}" != true ]; then
    pkg_name="myoxus"
    prod_name="Myoxus"
    if [ "${MYOXUS_UPDATE_E2E_CHANNEL:-stable}" != stable ]; then
      pkg_name="myoxus-${MYOXUS_UPDATE_E2E_CHANNEL}"
      prod_name="Myoxus-${MYOXUS_UPDATE_E2E_CHANNEL}"
    fi
    installed_ver=""
    if [ "$MYOXUS_UPDATE_E2E_BACKEND" = deb ]; then
      if dpkg-query -W -f='${Status}' "$pkg_name" >/dev/null 2>&1; then
        installed_ver="$(dpkg-query -W -f='${Version}' "$pkg_name" 2>/dev/null || true)"
        installed_ver="${installed_ver:-config-files}"
      fi
    elif [ "$MYOXUS_UPDATE_E2E_BACKEND" = rpm ]; then
      installed_ver="$(rpm -q --qf '%{VERSION}-%{RELEASE}' "$pkg_name" 2>/dev/null || true)"
    fi
    if [ -n "$installed_ver" ] && [[ "$installed_ver" != 9000.* ]]; then
      if pgrep -f "^/opt/${prod_name}/${prod_name}( |$)" >/dev/null 2>&1; then
        echo "Refusing to remove active CI package $pkg_name ($installed_ver)" >&2
        exit 1
      fi
      echo "Removing stale CI release-verification package $pkg_name ($installed_ver) before N/N+1" >&2
      if [ "$MYOXUS_UPDATE_E2E_BACKEND" = deb ]; then
        sudo -n apt-get purge -y "$pkg_name"
      elif [ "$MYOXUS_UPDATE_E2E_BACKEND" = rpm ]; then
        sudo -n dnf remove -y "$pkg_name"
      fi
    fi
  fi
fi
xvfb-run -a dbus-run-session -- build/scripts/test/run.sh --suite desktop.electron.update-e2e --include-manual --strict "${action_args[@]}"
