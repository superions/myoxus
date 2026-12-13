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
package_lock=()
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
  package_lock=(flock -w 300 /var/lib/forgejo-runner/package-maintenance.lock)
fi
"${package_lock[@]}" xvfb-run -a dbus-run-session -- build/scripts/test/run.sh --suite desktop.electron.update-e2e --include-manual --strict "${action_args[@]}"
