#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail
test_email="$E2E_USER_EMAIL"
test_password="$E2E_USER_PASSWORD"
test_api_url="$MYOXUS_API_URL"
test_frontend_url="$MYOXUS_FRONTEND_URL"
test_environment_id="$MYOXUS_PRODUCT_STACK_ID"
unset E2E_USER_EMAIL E2E_USER_PASSWORD MYOXUS_API_URL \
  MYOXUS_FRONTEND_URL MYOXUS_PRODUCT_STACK_ID
product_name=Myoxus
if [ "$BUILD_TYPE" != stable ]; then
  product_name="Myoxus-$BUILD_TYPE"
fi
test "$TARGET_ARCH" = x64
make_root="${PACKAGE_ROOT:-$PWD/client/apps/electron/out/$BUILD_TYPE/make/desktop-darwin-$TARGET_ARCH}"
evidence_root="${EVIDENCE_ROOT:-$PWD/output/electron-build/P-ELECTRON-BUILD-12/macos-x64}"
case "$1" in
  signed) ;;
  unsigned-test) evidence_root="${EVIDENCE_ROOT:-$PWD/output/electron-build/P-ELECTRON-BUILD-12/unsigned-test/macos-x64}" ;;
  *) exit 2 ;;
esac
expected_dmg="myoxus-$MYOXUS_RELEASE_VERSION-$BUILD_TYPE-macos-$TARGET_ARCH.dmg"
expected_zip="myoxus-$MYOXUS_RELEASE_VERSION-$BUILD_TYPE-macos-$TARGET_ARCH.zip"
test -f "$make_root/$expected_dmg"
test -f "$make_root/$expected_zip"
bash build/scripts/ci/verify-macos-packaging-artifacts.sh "$make_root" "$TARGET_ARCH"
hdiutil verify "$make_root/$expected_dmg"
runtime_root="$(mktemp -d)"
mount_point="$runtime_root/mount"
cleanup() {
  hdiutil detach "$mount_point" -force >/dev/null 2>&1 || true
  rm -rf "$runtime_root"
}
trap cleanup EXIT
mkdir -p "$mount_point" "$runtime_root/dmg/Applications" "$runtime_root/zip"
hdiutil attach "$make_root/$expected_dmg" \
  -readonly -nobrowse -mountpoint "$mount_point"
dmg_app="$(find "$mount_point" -maxdepth 2 -type d -name "$product_name.app" -print -quit)"
test -n "$dmg_app"
ditto "$dmg_app" "$runtime_root/dmg/Applications/$product_name.app"
hdiutil detach "$mount_point"
ditto -x -k "$make_root/$expected_zip" "$runtime_root/zip"
zip_app="$(find "$runtime_root/zip" -maxdepth 2 -type d -name "$product_name.app" -print -quit)"
test -n "$zip_app"
for format in dmg zip; do
  if [ "$format" = dmg ]; then
    app="$runtime_root/dmg/Applications/$product_name.app"
  else
    app="$zip_app"
  fi
  if [[ "$1" = unsigned-test ]]; then
    bash build/scripts/ci/verify-macos-adhoc-signature.sh "$app"
  else
    codesign --verify --deep --strict --verbose=2 "$app"
    spctl --assess --type execute --verbose=4 "$app"
  fi
  executable="$app/Contents/MacOS/$product_name"
  test -x "$executable"
  evidence="$evidence_root/$format"
  test ! -e "$evidence"
  E2E_USER_EMAIL="$test_email" \
    E2E_USER_PASSWORD="$test_password" \
    MYOXUS_API_URL="$test_api_url" \
    MYOXUS_PRODUCT_STACK_ID="$test_environment_id" \
    MYOXUS_FRONTEND_URL="$test_frontend_url" \
    MYOXUS_RELEASE_ARCH="$TARGET_ARCH" \
    MYOXUS_RELEASE_CHANNEL="$BUILD_TYPE" \
    MYOXUS_RELEASE_FORMAT="$format" \
    MYOXUS_RELEASE_PACKAGE_PATH="$make_root/myoxus-$MYOXUS_RELEASE_VERSION-$BUILD_TYPE-macos-$TARGET_ARCH.$format" \
    MYOXUS_RELEASE_PLATFORM=macos \
    MYOXUS_RELEASE_SOURCE_COMMIT="${PACKAGE_REVISION:-$GITHUB_SHA}" \
    MYOXUS_ELECTRON_EXECUTABLE="$executable" \
    MYOXUS_ELECTRON_RELEASE_EVIDENCE="$evidence" \
    bash build/scripts/ci/run-desktop-product-flow.sh
  test ! -e "$evidence/window-lifecycle"
  cp -R output/electron-build/P-ELECTRON-BUILD-04 \
    "$evidence/window-lifecycle"
done
