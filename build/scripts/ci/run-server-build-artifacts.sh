#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Matrix-owned native server build wrapper. It preserves the manual release
# artifact contract from server-build.yml while making the full command locally
# reproducible through build/scripts/test/run.sh.

set -euo pipefail

TOOLS_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd -P)"
REPO_ROOT="${SERVER_SOURCE_ROOT:-$TOOLS_ROOT}"
SERVER_BUILD_DIR="${SERVER_BUILD_DIR:-dist/server-build}"
SERVER_BUNDLE_NAME="${SERVER_BUNDLE_NAME:-myoxus-server-linux-x64}"
SERVER_BINARY_RENAMES="${SERVER_BINARY_RENAMES:-server:myoxus-server}"
SERVER_BINARY_NAMES="${SERVER_BINARY_NAMES:-server myoxus-cli myoxus-pdf-compiler}"
SERVER_PACKAGE_FORMATS="${SERVER_PACKAGE_FORMATS:-all}"
export SERVER_BINARY_RENAMES SERVER_BINARY_NAMES SERVER_PACKAGE_FORMATS

case "$SERVER_PACKAGE_FORMATS" in
  all)
    build_deb=true
    build_rpm=true
    ;;
  deb)
    build_deb=true
    build_rpm=false
    ;;
  rpm)
    build_deb=false
    build_rpm=true
    ;;
  *)
    echo "SERVER_PACKAGE_FORMATS must be all, deb, or rpm (got '$SERVER_PACKAGE_FORMATS')" >&2
    exit 2
    ;;
esac

cd "$REPO_ROOT"

required_tools=(readelf)
if [ "$build_deb" = true ]; then
  required_tools+=(dpkg-deb dpkg-shlibdeps)
fi
if [ "$build_rpm" = true ]; then
  required_tools+=(rpmbuild rpm2cpio cpio)
fi
for tool in "${required_tools[@]}"; do
  command -v "$tool" >/dev/null || { echo "Native packaging requires $tool" >&2; exit 1; }
done
if [ -n "${SERVER_PREBUILT_BIN_DIR:-}" ]; then
  bash "$TOOLS_ROOT/build/scripts/ci/verify-runner-toolchain.sh" --rust
else
  bash "$TOOLS_ROOT/build/scripts/ci/verify-runner-toolchain.sh" --rust --rust-components
fi
# Public source archives have no private Git history; validate their shipped bytes.
node build/scripts/ci/verify-server-source-provenance.mjs --source-tree
if [ "${SKIP_SERVER_LEGAL_SELFTEST:-false}" != "true" ]; then
  bash build/scripts/release/test-server-legal.sh
fi
bash "$TOOLS_ROOT/build/scripts/ci/prepare-artifact-dir.sh" "$SERVER_BUILD_DIR"

bundle_dir="$SERVER_BUILD_DIR/bundle/$SERVER_BUNDLE_NAME"
git_sha="${GITHUB_SHA:-$(git rev-parse HEAD)}"
unset SERVER_BUILD_REVISION
server_version="$(
  cargo metadata --manifest-path server/Cargo.toml --format-version=1 --no-deps \
    | python3 -c 'import json,sys; data=json.load(sys.stdin); print(next(p["version"] for p in data["packages"] if p["name"] == "myoxus-api"))'
)"
# A metadata-only retry of the same version can consume the already accepted
# packages. The existing reuse path below still verifies every checksum/input.
if [ -z "${SERVER_PREBUILT_BIN_DIR:-}" ] && [ -z "${SERVER_REUSE_RUN:-}" ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then
  for accepted in "${CI_RUNNER_CACHE:-/var/cache/ci-runner}/artifacts/$GITHUB_REPOSITORY/server-release/"*; do
    sbom="$accepted/bundle/$SERVER_BUNDLE_NAME/legal/sbom/server.cdx.json"
    [ -f "$sbom" ] || continue
    [ "$(jq -r '.metadata.component.version' "$sbom")" = "$server_version" ] || continue
    accepted_revision="$(jq -r '.metadata.component.properties[] | select(.name == "myoxus:git-revision") | .value' "$sbom")"
    [[ "$accepted_revision" =~ ^[0-9a-f]{40}$ ]] || continue
    if git diff --quiet "$accepted_revision" HEAD -- server vendor .cargo rust-toolchain.toml LICENSE build/dependencies \
      build/scripts/ci/collect-server-binaries.sh build/scripts/ci/collect-server-runtime-assets.sh \
      docs/ops/deployment/systemd/myoxus-api.service docs/ops/deployment/systemd/myoxus.env.example; then
      SERVER_REUSE_RUN="$(basename "$accepted")"; SERVER_REUSE_RUN="${SERVER_REUSE_RUN%%-*}"
      break
    fi
  done
fi
if [ -n "${SERVER_PREBUILT_BIN_DIR:-}" ]; then
  prebuilt_dir="$SERVER_PREBUILT_BIN_DIR"
  test -d "$prebuilt_dir" || { echo "Missing SERVER_PREBUILT_BIN_DIR: $prebuilt_dir" >&2; exit 1; }
  if [ -f "$prebuilt_dir/SHA256SUMS" ]; then
    bash "$TOOLS_ROOT/build/scripts/ci/verify-sha256sums.sh" "$prebuilt_dir" >/dev/null
  fi
  test -f "$prebuilt_dir/SOURCE_REVISION" || { echo "Prebuilt binary directory lacks SOURCE_REVISION" >&2; exit 1; }
  test -f "$prebuilt_dir/SERVER_VERSION" || { echo "Prebuilt binary directory lacks SERVER_VERSION" >&2; exit 1; }
  prebuilt_sha="$(tr -d '[:space:]' <"$prebuilt_dir/SOURCE_REVISION")"
  prebuilt_version="$(tr -d '[:space:]' <"$prebuilt_dir/SERVER_VERSION")"
  [ "$prebuilt_sha" = "$git_sha" ] || {
    echo "Prebuilt binaries belong to $prebuilt_sha, expected $git_sha" >&2
    exit 1
  }
  [ "$prebuilt_version" = "$server_version" ] || {
    echo "Prebuilt binaries belong to version $prebuilt_version, expected $server_version" >&2
    exit 1
  }
  mkdir -p "$bundle_dir/bin"
  for binary in myoxus-server myoxus-cli myoxus-pdf-compiler; do
    test -x "$prebuilt_dir/$binary" || { echo "Missing executable prebuilt binary: $prebuilt_dir/$binary" >&2; exit 1; }
    install -m 0755 "$prebuilt_dir/$binary" "$bundle_dir/bin/$binary"
  done
  bash "$TOOLS_ROOT/build/scripts/ci/collect-server-runtime-assets.sh" \
    server \
    docs/ops/deployment \
    "$bundle_dir" \
    "$bundle_dir/bin/myoxus-cli"

  source_date_epoch="${SOURCE_DATE_EPOCH:-$(git show -s --format=%ct "$git_sha")}"
  bash build/scripts/release/assemble-server-legal.sh \
    "$bundle_dir/legal" \
    "$git_sha" \
    "$server_version" \
    "$source_date_epoch"
elif [ -n "${SERVER_REUSE_RUN:-}" ]; then
  [[ "$SERVER_REUSE_RUN" =~ ^[0-9]+$ ]] || { echo "Expected a native build run number" >&2; exit 2; }
  candidates=("${CI_RUNNER_CACHE:-/var/cache/ci-runner}/artifacts/${GITHUB_REPOSITORY:?}/server-build/$SERVER_REUSE_RUN-"*)
  test "${#candidates[@]}" -eq 1 && test -d "${candidates[0]}"
  previous="${candidates[0]}"
  bash "$TOOLS_ROOT/build/scripts/ci/verify-sha256sums.sh" "$previous" >/dev/null
  retained="$previous/bundle/$SERVER_BUNDLE_NAME"
  revision=$(jq -er '.metadata.component.properties[] | select(.name == "myoxus:git-revision") | .value' "$retained/legal/sbom/server.cdx.json")
  [[ "$revision" =~ ^[0-9a-f]{40}$ ]]
  # Repack only when the actual compiled code/assets still match; reports and
  # packaging-only corrections do not require another compiler or SBOM run.
  git diff --exit-code "$revision" HEAD -- server vendor .cargo rust-toolchain.toml LICENSE build/dependencies \
    build/scripts/ci/collect-server-binaries.sh build/scripts/ci/collect-server-runtime-assets.sh \
    docs/ops/deployment/systemd/myoxus-api.service docs/ops/deployment/systemd/myoxus.env.example >/dev/null
  export SERVER_BUILD_REVISION="$revision"
  packaging_revision=$(sed -n 's/^- packaging-sha: //p' "$previous/SERVER_BUILD.md" 2>/dev/null || true)
  # Test/workflow-only corrections reuse the finished packages as well when the
  # retained run already contains every requested format.
  can_reuse_packages=true
  if [ "$build_deb" = true ] && ! find "$previous/packages/deb" -maxdepth 1 -type f -name '*.deb' -print -quit 2>/dev/null | grep -q .; then
    can_reuse_packages=false
  fi
  if [ "$build_rpm" = true ] && ! find "$previous/packages/rpm" -maxdepth 1 -type f -name '*.rpm' -print -quit 2>/dev/null | grep -q .; then
    can_reuse_packages=false
  fi
  if [ "$can_reuse_packages" = true ] && [[ "$packaging_revision" =~ ^[0-9a-f]{40}$ ]] &&
    git diff --quiet "$packaging_revision" HEAD -- build/server/packages \
      build/scripts/ci/package-server-deb.sh build/scripts/ci/package-server-rpm.sh \
      build/scripts/ci/stage-server-package.sh build/scripts/ci/create-server-bundle-archive.sh; then
    cp -a "$previous/." "$SERVER_BUILD_DIR/"
    bash "$TOOLS_ROOT/build/scripts/ci/verify-server-build-artifacts.sh" "$SERVER_BUILD_DIR"
    echo "Reused complete native artifacts from run $SERVER_REUSE_RUN; no compilation or repackaging."
    exit 0
  fi
  mkdir -p "$(dirname "$bundle_dir")"
  cp -a "$retained" "$bundle_dir"
else
  (
    cd server
    # Build only the three shipped production binaries with their declared feature
    # set — matching build/server/Dockerfile and skipping test/unused features.
    cargo build --locked --release --bins -p myoxus-api -p myoxus-cli -p myoxus-pdf-export
  )

  bash "$TOOLS_ROOT/build/scripts/ci/collect-server-binaries.sh" \
    server \
    "${CARGO_TARGET_DIR:-server/target}/release" \
    "$bundle_dir/bin"
  bash "$TOOLS_ROOT/build/scripts/ci/collect-server-runtime-assets.sh" \
    server \
    docs/ops/deployment \
    "$bundle_dir" \
    "$bundle_dir/bin/myoxus-cli"

  source_date_epoch="${SOURCE_DATE_EPOCH:-$(git show -s --format=%ct "$git_sha")}"
  bash build/scripts/release/assemble-server-legal.sh \
    "$bundle_dir/legal" \
    "$git_sha" \
    "$server_version" \
    "$source_date_epoch"

fi

mkdir -p "$SERVER_BUILD_DIR/packages"
# Translate SemVer prerelease hyphen to Debian/RPM tilde (1.0.0-rc.1 -> 1.0.0~rc.1)
# so RPM accepts the version string and dpkg/rpm sort prereleases older than GA.
tilde='~'
native_version="${server_version/-/$tilde}"
native_version="${native_version//-/.}"
package_version="${native_version}+git.${git_sha:0:12}"
# Run archive, DEB and RPM packaging concurrently on independent temp trees.
pkg_pids=()
bash "$TOOLS_ROOT/build/scripts/ci/create-server-bundle-archive.sh" \
  "$SERVER_BUILD_DIR/bundle" \
  "$SERVER_BUNDLE_NAME" \
  "$SERVER_BUILD_DIR/archives" &
pkg_pids+=("$!")
if [ "$build_deb" = true ]; then
  bash "$TOOLS_ROOT/build/scripts/ci/package-server-deb.sh" \
    "$SERVER_BUILD_DIR/bundle/$SERVER_BUNDLE_NAME" \
    "$SERVER_BUILD_DIR/packages/deb" \
    "$package_version" \
    amd64 &
  pkg_pids+=("$!")
fi
if [ "$build_rpm" = true ]; then
  bash "$TOOLS_ROOT/build/scripts/ci/package-server-rpm.sh" \
    "$bundle_dir" \
    "$SERVER_BUILD_DIR/packages/rpm" \
    "$package_version" \
    x86_64 &
  pkg_pids+=("$!")
fi
pkg_failed=0
for pid in "${pkg_pids[@]}"; do
  if ! wait "$pid"; then
    pkg_failed=1
  fi
done
[ "$pkg_failed" -eq 0 ] || exit 1

bash "$TOOLS_ROOT/build/scripts/ci/write-server-build-summary.sh" "$SERVER_BUILD_DIR"
bash "$TOOLS_ROOT/build/scripts/ci/write-artifact-manifest.sh" "$SERVER_BUILD_DIR"
bash "$TOOLS_ROOT/build/scripts/ci/write-sha256sums.sh" "$SERVER_BUILD_DIR"
bash "$TOOLS_ROOT/build/scripts/ci/verify-server-build-artifacts.sh" "$SERVER_BUILD_DIR"
