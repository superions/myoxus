#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# Source in the checkout. Use the reviewed CLI directly, including from
# nested build commands. No account-wide Corepack activation or shim writes.
set -euo pipefail
test "$(node -p 'process.versions.node.split(".")[0]')" = 26
yarn_path="$(sed -n 's/^yarnPath: //p' .yarnrc.yml)"
test "$yarn_path" = .yarn/releases/yarn-4.19.0.cjs
test -x "$yarn_path"
if [[ ! "$(command -v yarn || true)" -ef "$PWD/$yarn_path" ]]; then
  if [[ -z "${RUNNER_TEMP:-}" ]]; then
    # Local invocations have no Actions job cleanup. Use the existing PATH.
    test "$(yarn --version)" = 4.19.0
  else
    tools="$(mktemp -d "$RUNNER_TEMP/electron-tools-XXXXXX")"
    ln -s "$PWD/$yarn_path" "$tools/yarn"
    export PATH="$tools:$PATH"
    if [[ -n "${GITHUB_PATH:-}" ]]; then printf '%s\n' "$tools" >> "$GITHUB_PATH"; fi
  fi
fi
test "yarn@$(yarn --version)" = "$(node -p 'require("./package.json").packageManager')"
if [[ "$(uname -s)" == Linux && -n "${GITHUB_ENV:-}" ]]; then
  export SWC_NATIVE_BINDING_CACHE="${SWC_NATIVE_BINDING_CACHE:-$HOME/.myoxus-swc-native-cache}"
  mkdir -p "$SWC_NATIVE_BINDING_CACHE"
  chmod 700 "$SWC_NATIVE_BINDING_CACHE"
  printf 'SWC_NATIVE_BINDING_CACHE=%s\n' "$SWC_NATIVE_BINDING_CACHE" >> "$GITHUB_ENV"
fi
node --version
yarn --version
