#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Matrix-owned dependency/provenance report wrapper. Repository-wide audit
# tools preserve known debt as reports, while explicit hard policies such as
# the Electron closure audit propagate their failure through the blocking
# matrix suite.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
REPORT_DIR="${REPORT_DIR:-dist/ci/dependency-health}"

cd "$REPO_ROOT"

bash build/scripts/ci/verify-runner-toolchain.sh --node --rust
bash build/scripts/ci/prepare-artifact-dir.sh "$REPORT_DIR"

# Only prerequisite and artifact-directory failures stop the run early. Keep
# the status of each blocking check while independent reports finish.
failures=()
run_report_step() {
  local label="$1"
  shift
  echo "==> $label"
  if "$@"; then
    return 0
  else
    echo "dependency-health: $label reported status $? (advisory)" >&2
  fi
}

run_policy_step() {
  local label="$1"
  shift
  echo "==> $label"
  if "$@"; then
    return 0
  else
    local status=$?
    failures+=("$label (exit $status)")
    echo "dependency-health: $label failed (exit $status). Continuing independent checks." >&2
  fi
}

run_report_step "Yarn audit report" \
  env AUDIT_MIN_SEVERITY=moderate \
  AUDIT_OUTPUT="$REPORT_DIR/yarn-audit.json" \
  bash build/scripts/ci/yarn-audit-local.sh

run_policy_step "Native dependency locks" node build/scripts/ci/verify-native-dependency-locks.mjs
run_policy_step "Electron updater materialization" "${PYTHON:-python3}" build/scripts/dependencies/materialize-electron-updater.py --check
run_policy_step "Electron updater source" node build/scripts/ci/verify-electron-updater-source.mjs
run_policy_step "Paste consumer materialization" "${PYTHON:-python3}" build/scripts/dependencies/materialize-paste-consumers.py --check
run_policy_step "Paste consumers" node build/scripts/ci/verify-paste-consumers.mjs
run_policy_step "Renderer sources" "${PYTHON:-python3}" build/scripts/dependencies/verify-renderer-sources.py
run_policy_step "Client render dependencies" node --test build/scripts/ci/test-client-render-dependencies.mjs
run_policy_step "Android Gradle OSV" env GRADLE_OSV_OUTPUT="$REPORT_DIR/android-gradle-osv.json" \
  node build/scripts/ci/audit-gradle-locks-osv.mjs

# The React Router 7 advisory is limited to its unstable RSC mode. Build every
# shipping client target so the general policy can prove that the mode is also
# absent from emitted code rather than trusting source declarations alone.
for package in @myoxus/web @myoxus/admin @myoxus/electron-renderer; do
  run_policy_step "Build dependency-policy artifact: $package" yarn myoxus bundle -p "$package"
done

run_policy_step "General release dependency policy" \
  node build/scripts/ci/verify-release-dependency-policy.mjs \
  --audit-file "$REPORT_DIR/yarn-audit.json" \
  --report "$REPORT_DIR/release-dependency-policy.json"

# The general client policy and Electron's stricter Main/Preload/build policy
# are complementary. Neither policy can downgrade the other's finding.
run_policy_step "Electron dependency policy" \
  node build/scripts/ci/verify-electron-dependency-policy.mjs \
  --audit-file "$REPORT_DIR/yarn-audit.json" \
  --report "$REPORT_DIR/electron-dependency-policy.json"

# RUSTSEC-2026-0197 is currently unpatched upstream. Its only accepted
# classification is a reproducible non-callability proof; unlike broad audit
# reporting, this source guard is therefore blocking.
run_policy_step "Merman dependency reachability" node build/scripts/ci/verify-merman-cgmath-reachability.mjs

run_report_step "Duplicate dependency report" \
  bash build/scripts/ci/detect-dep-duplicates.sh --report
run_policy_step "Stage duplicate report" cp -v docs/dev/dep-duplicates-report.md "$REPORT_DIR/dep-duplicates-report.md"

run_report_step "Yjs compatibility report" \
  bash -c 'bash build/scripts/ci/yjs-compat-local.sh 2>&1 | tee "$1/yjs-compat.log"' bash "$REPORT_DIR"

run_policy_step "Server Cargo policy fixtures" "${PYTHON:-python3}" build/scripts/ci/test-server-cargo-audit.py
run_policy_step "Server Cargo audit" env \
  CARGO_AUDIT_JSON_OUTPUT="$REPORT_DIR/cargo-audit.json" \
  CARGO_AUDIT_POLICY_OUTPUT="$REPORT_DIR/server-cargo-policy.json" \
  bash build/scripts/ci/cargo-audit-local.sh

# The separate client-native lock is evaluated for the Electron N-API roots per target.
run_policy_step "Electron Cargo audit" bash build/scripts/ci/audit-electron-cargo-targets.sh "$REPORT_DIR/electron-cargo"
run_policy_step "Stage Electron Cargo report" cp "$REPORT_DIR/electron-cargo/summary.json" "$REPORT_DIR/electron-cargo-audit.json"

run_policy_step "Stage provenance inventory" cp -v docs/provenance-inventory.md "$REPORT_DIR/provenance-inventory.md"
run_policy_step "Write dependency summary" bash build/scripts/ci/write-dependency-health-summary.sh \
  "$REPORT_DIR" \
  docs/provenance-inventory.md "${failures[@]}"
run_policy_step "Write report manifest" bash build/scripts/ci/write-artifact-manifest.sh "$REPORT_DIR"
run_policy_step "Verify report artifacts" bash build/scripts/ci/verify-dependency-health-artifacts.sh "$REPORT_DIR"
if (( ${#failures[@]} )); then
  printf 'dependency-health: blocking failure: %s\n' "${failures[@]}" >&2
  exit 1
fi
