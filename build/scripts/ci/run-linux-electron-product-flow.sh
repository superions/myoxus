#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Hold the native package lock from install through restart.
set -euo pipefail
umask 077
email="${E2E_USER_EMAIL:?}"
password="${E2E_USER_PASSWORD:?}"
unset E2E_USER_EMAIL E2E_USER_PASSWORD
test "$(node -p 'process.versions.node.split(".")[0]')" = 26
root="$(mktemp -d /tmp/myoxus-flow-XXXXXXXX)"
installed_package=""
cleanup() {
  local rc=$?
  # dbus-run-session returns before the document portal releases its FUSE
  # mount. Never traverse portal files, even if the session fails to exit.
  local deadline=$((SECONDS+10))
  while grep -Fq " $root/" /proc/self/mountinfo; do
    if (( SECONDS >= deadline )); then
      echo "Mount still active below $root after D-Bus shutdown" >&2
      rc=1
      break
    fi
    sleep 0.1
  done
  if [[ -n "$installed_package" ]]; then
    if [[ "$PACKAGE_FORMAT" == deb ]]; then
      sudo -n apt-get purge -y "$installed_package" || rc=1
    elif [[ "$PACKAGE_FORMAT" == rpm ]]; then
      sudo -n dnf remove -y "$installed_package" || rc=1
    fi
  fi
  rm -rf --one-file-system -- "$root"
  return "$rc"
}
trap cleanup EXIT
export XDG_RUNTIME_DIR="$root/run"
mkdir "$XDG_RUNTIME_DIR"
export MYOXUS_RELEASE_ARCH=x64 MYOXUS_RELEASE_PLATFORM=linux
export MYOXUS_RELEASE_CHANNEL="$BUILD_TYPE" MYOXUS_RELEASE_SOURCE_COMMIT="${PACKAGE_REVISION:-$GITHUB_SHA}"
export MYOXUS_RELEASE_FORMAT="$PACKAGE_FORMAT"
export MYOXUS_ELECTRON_RELEASE_EVIDENCE="$PWD/output/linux-install-$PACKAGE_FORMAT/runtime"
export MYOXUS_RELEASE_PACKAGE_PATH="$PWD/dist/release-linux/linux/myoxus-$MYOXUS_RELEASE_VERSION-$BUILD_TYPE-linux-x64.$PACKAGE_FORMAT"
test ! -e "$MYOXUS_ELECTRON_RELEASE_EVIDENCE"
unset MYOXUS_ELECTRON_EXECUTABLE MYOXUS_ELECTRON_LAUNCH_COMMAND MYOXUS_ELECTRON_LAUNCH_ARGUMENTS
case "$PACKAGE_FORMAT" in
  deb|rpm)
    exec 9>/var/lib/forgejo-runner/package-maintenance.lock
    flock -w 300 9
    node build/scripts/ci/verify-installed-linux-package.mjs dist/release-linux "$PACKAGE_FORMAT"
    if [[ "$BUILD_TYPE" == stable ]]; then
      installed_package="myoxus"
    else
      installed_package="myoxus-$BUILD_TYPE"
    fi
    MYOXUS_ELECTRON_EXECUTABLE="$(node -p "require('./output/linux-install-$PACKAGE_FORMAT/startup.json').executable")"
    export MYOXUS_ELECTRON_EXECUTABLE
    ;;
  flatpak)
    bash build/scripts/ci/verify-sha256sums.sh dist/release-linux
    test -f "$MYOXUS_RELEASE_PACKAGE_PATH"
    case "$BUILD_TYPE" in
      stable) id=org.myoxus.desktop ;;
      beta|internal) id="org.myoxus.$BUILD_TYPE" ;;
      *) exit 2 ;;
    esac
    # Keep OSTree, remotes, runtime and profiles out of the runner's user installation.
    export MYOXUS_ELECTRON_LAUNCH_COMMAND="$root/launch"
    (
      export HOME="$root/home" XDG_DATA_HOME="$root/data" XDG_CONFIG_HOME="$root/config" XDG_CACHE_HOME="$root/cache"
      mkdir "$HOME" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
      ostree init --repo="$root/ostree" --mode=archive-z2
      flatpak build-import-bundle "$root/ostree" "$MYOXUS_RELEASE_PACKAGE_PATH"
      flatpak build-update-repo "$root/ostree"
      flatpak --user remote-add --no-gpg-verify local "file://$root/ostree"
      ref="$id//$BUILD_TYPE"
      runtime="$(flatpak --user remote-info --show-metadata local "$ref" | sed -n 's/^runtime=//p')"
      [[ "$runtime" =~ ^org\.freedesktop\.Platform/x86_64/[0-9]+\.[0-9]+$ ]]
      flatpak --user remote-add --from flathub https://dl.flathub.org/repo/flathub.flatpakrepo
      flatpak --user install --noninteractive --no-related flathub "$runtime"
      flatpak --user install --noninteractive local "$ref"
      test "$(flatpak --user info --show-commit "$ref")" = "$(flatpak --user remote-info --show-commit local "$ref")"
      {
        echo '#!/usr/bin/env bash'
        echo 'set -euo pipefail'
        printf 'export HOME=%q XDG_DATA_HOME=%q XDG_CONFIG_HOME=%q XDG_CACHE_HOME=%q\n' "$HOME" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"
        printf 'exec flatpak --user run --filesystem=%q %q "$@"\n' "$PWD/output" "$ref"
      } >"$MYOXUS_ELECTRON_LAUNCH_COMMAND"
      chmod 700 "$MYOXUS_ELECTRON_LAUNCH_COMMAND"
    )
    ;;
  *) exit 2 ;;
esac
E2E_USER_EMAIL="$email" E2E_USER_PASSWORD="$password" \
  xvfb-run -a -s '-screen 0 1440x1000x24' dbus-run-session -- \
    bash build/scripts/ci/run-desktop-product-flow.sh
test -s "$MYOXUS_ELECTRON_RELEASE_EVIDENCE/product-flow.json"
