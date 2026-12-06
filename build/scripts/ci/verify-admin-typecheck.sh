#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
cd "$ROOT"

# Build the declared Admin project-reference graph incrementally through
# composite .tsbuildinfo caches (matching verify-core-typecheck.sh). Every
# referenced package emits declarations into gitignored .tsbuild/ directories,
# independent of Rspack dist/ bundles; pass --force explicitly for a clean rebuild.
yarn tsc -b client/admin/workspaces/admin/tsconfig.json --pretty false "$@"
