#!/usr/bin/env bash
# Stream or tail logs from one or all selfhost stack services.
# Run from anywhere in the repo.
#
# Usage:
#   build/scripts/server/stack-logs.sh [service] [--tail N]
#
# Examples:
#   build/scripts/server/stack-logs.sh           # follow all services
#   build/scripts/server/stack-logs.sh api        # follow API logs only
#   build/scripts/server/stack-logs.sh api --tail 100  # last 100 lines then follow

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
if [ -n "${MYOXUS_RUNTIME_PROFILE:-}" ]; then
  # shellcheck source=build/scripts/server/require-runtime-profile.sh
  source "$REPO_ROOT/build/scripts/server/require-runtime-profile.sh" verify
fi
COMPOSE_FILE="$REPO_ROOT/build/server/docker-compose.selfhost.yml"
DEV_OVERRIDE_FILE="$REPO_ROOT/build/server/docker-compose.dev-override.yml"

docker compose -f "$COMPOSE_FILE" -f "$DEV_OVERRIDE_FILE" logs -f "$@"
