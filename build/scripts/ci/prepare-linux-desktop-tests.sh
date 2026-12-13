#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail
. build/scripts/ci/verify-posix-electron-toolchain.sh
# Install owners consume already-built packages. Linking the entire renderer,
# Rust and editor build graph exhausted memory on the Ubuntu runner.
YARN_ENABLE_IMMUTABLE_INSTALLS=true YARN_ENABLE_SCRIPTS=false \
  yarn workspaces focus @myoxus-test/electron
git diff --exit-code HEAD -- yarn.lock
node node_modules/playwright/cli.js install chromium
