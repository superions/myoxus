#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# The same server lock, raw scanner output and review policy are used locally and in CI.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
cd "$repo_root"

raw="${CARGO_AUDIT_JSON_OUTPUT:-}"
if [[ -z "$raw" ]]; then
  raw="$(mktemp)"
  trap 'rm -f "$raw"' EXIT
fi
mkdir -p "$(dirname "$raw")"
exec 3>"$raw"

if ! command -v cargo-audit >/dev/null; then
  cargo install --locked cargo-audit --version 0.22.1 --quiet
fi

# Leave findings unfiltered. Independently validate every warning in the JSON
# so a scanner failure cannot be mistaken for a reviewed maintenance warning.
status=0
(cd server && cargo audit --file Cargo.lock --json) >&3 || status=$?
exec 3>&-
"${PYTHON:-python3}" build/scripts/ci/verify-server-cargo-audit.py \
  "$raw" "$status" "${CARGO_AUDIT_POLICY_OUTPUT:-}"
