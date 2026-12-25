#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
# SPDX-License-Identifier: AGPL-3.0-or-later

# Repo-free, idempotent self-host bootstrap and lifecycle helper bundled inside
# the Myoxus Web static OCI artifact (`/myoxus-artifact/deployment/`).
#
# Prepares persistent state, secrets (0600, owned by MYOXUS_API_USER), materialized
# static Web/Admin roots, validated server templates, and `.env`, then starts or
# upgrades the hardened Compose stack and verifies `/health`, `/ready`, and
# `/adminfrontend/`. Never overwrites existing secrets, DB volumes, or
# `runtime-config/local.yaml`.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
MODE="install"
IMAGE_PREFIX=""
VERSION=""
SERVER_TAG=""
FRONTEND_TAG=""
PROFILE=""
ORIGIN=""
BIND_HOST=""
FRONTEND_PORT=""
STATE_DIR=""
PROJECT_NAME=""
API_USER=""
PULL=true
WAIT_SECONDS=120
TEMP_BUNDLE_DIR=""
TEMP_CONTAINER=""

usage() {
  cat <<'EOF'
Usage:
  quickstart-selfhost.sh --version <tag> [options]
  quickstart-selfhost.sh --upgrade --version <tag> [options]
  quickstart-selfhost.sh --check [--state-dir <dir>]

Modes:
  (default)             Bootstrap state, secrets, static frontends, templates, and start Myoxus
  --upgrade             Upgrade to the selected tag(s) while preserving secrets, volumes, and local.yaml
  --check               Read-only health, readiness, secret-permission, and release-identity check

Options:
  --version <tag>       Release or commit tag used for Server, Web, and Admin images
  --server-tag <tag>    Override server image tag independently of frontend tag
  --frontend-tag <tag>  Override Web/Admin image tag independently of server tag
  --image-prefix <reg>  OCI image prefix (default: ghcr.io/superions)
  --profile <name>      Memory/swap ceiling profile: small (default, 2-4 GiB host) or standard (16 GiB+)
  --origin <url>        Public browser origin (default: http://localhost:<port>)
  --bind-host <ip>      Host interface for frontend Nginx port (default: 127.0.0.1)
  --port <port>         Host port for frontend Nginx (default: 3010)
  --state-dir <dir>     Persistent host state directory (default: ./myoxus-state)
  --project <name>      Docker Compose project name (default: myoxus)
  --api-user <uid:gid>  Numeric UID:GID for the API container (default: 1000:1000)
  --no-pull             Use already-present local images instead of pulling from registry
  --wait-seconds <sec>  Startup readiness timeout in seconds (default: 120)
  -h, --help            Show this help message
EOF
}

fail() {
  echo "[FAIL] $*" >&2
  exit 1
}

info() {
  echo "[INFO] $*"
}

pass() {
  echo "[PASS] $*"
}

cleanup() {
  if [[ -n "$TEMP_CONTAINER" ]]; then
    docker rm -f "$TEMP_CONTAINER" >/dev/null 2>&1 || true
  fi
  if [[ -n "$TEMP_BUNDLE_DIR" && -d "$TEMP_BUNDLE_DIR" ]]; then
    rm -rf "$TEMP_BUNDLE_DIR"
  fi
}
trap cleanup EXIT

while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) MODE="check"; shift ;;
    --upgrade) MODE="upgrade"; shift ;;
    --version) [[ $# -ge 2 ]] || fail "--version requires a value"; VERSION="$2"; shift 2 ;;
    --server-tag) [[ $# -ge 2 ]] || fail "--server-tag requires a value"; SERVER_TAG="$2"; shift 2 ;;
    --frontend-tag) [[ $# -ge 2 ]] || fail "--frontend-tag requires a value"; FRONTEND_TAG="$2"; shift 2 ;;
    --image-prefix) [[ $# -ge 2 ]] || fail "--image-prefix requires a value"; IMAGE_PREFIX="$2"; shift 2 ;;
    --profile) [[ $# -ge 2 ]] || fail "--profile requires a value"; PROFILE="$2"; shift 2 ;;
    --origin) [[ $# -ge 2 ]] || fail "--origin requires a value"; ORIGIN="$2"; shift 2 ;;
    --bind-host) [[ $# -ge 2 ]] || fail "--bind-host requires a value"; BIND_HOST="$2"; shift 2 ;;
    --port) [[ $# -ge 2 ]] || fail "--port requires a value"; FRONTEND_PORT="$2"; shift 2 ;;
    --state-dir) [[ $# -ge 2 ]] || fail "--state-dir requires a value"; STATE_DIR="$2"; shift 2 ;;
    --project) [[ $# -ge 2 ]] || fail "--project requires a value"; PROJECT_NAME="$2"; shift 2 ;;
    --api-user) [[ $# -ge 2 ]] || fail "--api-user requires a value"; API_USER="$2"; shift 2 ;;
    --no-pull) PULL=false; shift ;;
    --wait-seconds) [[ $# -ge 2 ]] || fail "--wait-seconds requires a value"; WAIT_SECONDS="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) fail "unknown argument: $1 (use --help for usage)" ;;
  esac
done

require_cmd() {
  local cmd="$1" hint="${2:-}"
  if ! command -v "$cmd" >/dev/null 2>&1; then
    if [[ -n "$hint" ]]; then
      fail "missing required command '$cmd' ($hint)"
    fi
    fail "missing required command '$cmd'"
  fi
}

require_cmd docker "install Docker Engine / Docker Desktop"
docker compose version >/dev/null 2>&1 || fail "Docker Compose v2 plugin ('docker compose') is required"
require_cmd curl "install curl"
require_cmd tar "install tar"

if [[ "$MODE" != "check" ]]; then
  require_cmd flock "install util-linux on Linux (e.g. 'sudo apt install util-linux') or 'brew install flock' on macOS"
fi

# Resolve state directory to a safe absolute path without relying on GNU readlink -f.
resolve_abs_path() {
  local raw="$1"
  local parent base
  if [[ "$raw" != /* ]]; then
    raw="$PWD/$raw"
  fi
  if [[ -d "$raw" ]]; then
    (cd "$raw" && pwd -P)
    return
  fi
  parent="$(dirname "$raw")"
  base="$(basename "$raw")"
  if [[ -d "$parent" ]]; then
    printf '%s/%s\n' "$(cd "$parent" && pwd -P)" "$base"
    return
  fi
  printf '%s\n' "$raw"
}

STATE_DIR="$(resolve_abs_path "${STATE_DIR:-$PWD/myoxus-state}")"
case "$STATE_DIR" in
  /|/usr|/var|/opt|/srv|/home|/Users|/etc|/tmp)
    fail "refusing unsafe --state-dir: $STATE_DIR"
    ;;
esac
ENV_FILE="$STATE_DIR/.env"

# Safely read existing key=value lines from .env without evaluating arbitrary shell code.
read_env_value() {
  local file="$1" key="$2"
  [[ -f "$file" ]] || return 0
  awk -F= -v k="$key" '
    $0 ~ "^[[:space:]]*" k "=" {
      sub("^[[:space:]]*" k "=", "", $0)
      gsub(/^["'"'"']|["'"'"']$/, "", $0)
      val = $0
    }
    END { if (val != "") print val }
  ' "$file"
}

EXISTING_PREFIX="$(read_env_value "$ENV_FILE" MYOXUS_IMAGE_PREFIX)"
EXISTING_SERVER_TAG="$(read_env_value "$ENV_FILE" MYOXUS_SERVER_IMAGE_TAG)"
EXISTING_FRONTEND_TAG="$(read_env_value "$ENV_FILE" MYOXUS_FRONTEND_IMAGE_TAG)"
EXISTING_PROFILE="$(read_env_value "$ENV_FILE" MYOXUS_MEMORY_PROFILE)"
EXISTING_ORIGIN="$(read_env_value "$ENV_FILE" MYOXUS_SERVER_ORIGIN)"
EXISTING_BIND_HOST="$(read_env_value "$ENV_FILE" MYOXUS_FRONTEND_BIND_HOST)"
EXISTING_PORT="$(read_env_value "$ENV_FILE" MYOXUS_FRONTEND_PORT)"
EXISTING_PROJECT="$(read_env_value "$ENV_FILE" COMPOSE_PROJECT_NAME)"
EXISTING_API_USER="$(read_env_value "$ENV_FILE" MYOXUS_API_USER)"

IMAGE_PREFIX="${IMAGE_PREFIX:-${EXISTING_PREFIX:-${MYOXUS_IMAGE_PREFIX:-ghcr.io/superions}}}"
SERVER_TAG="${SERVER_TAG:-${VERSION:-${EXISTING_SERVER_TAG:-${MYOXUS_SERVER_IMAGE_TAG:-}}}}"
FRONTEND_TAG="${FRONTEND_TAG:-${VERSION:-${EXISTING_FRONTEND_TAG:-${MYOXUS_FRONTEND_IMAGE_TAG:-}}}}"
PROFILE="${PROFILE:-${EXISTING_PROFILE:-small}}"
BIND_HOST="${BIND_HOST:-${EXISTING_BIND_HOST:-127.0.0.1}}"
FRONTEND_PORT="${FRONTEND_PORT:-${EXISTING_PORT:-3010}}"
ORIGIN="${ORIGIN:-${EXISTING_ORIGIN:-http://localhost:${FRONTEND_PORT}}}"
PROJECT_NAME="${PROJECT_NAME:-${EXISTING_PROJECT:-myoxus}}"
API_USER="${API_USER:-${EXISTING_API_USER:-1000:1000}}"

[[ "$FRONTEND_PORT" =~ ^[0-9]+$ ]] && [[ "$FRONTEND_PORT" -ge 1 && "$FRONTEND_PORT" -le 65535 ]] ||
  fail "invalid --port: $FRONTEND_PORT"
[[ "$WAIT_SECONDS" =~ ^[0-9]+$ ]] && [[ "$WAIT_SECONDS" -ge 5 ]] ||
  fail "invalid --wait-seconds: $WAIT_SECONDS"
[[ "$PROJECT_NAME" =~ ^[a-z0-9][a-z0-9_-]*$ ]] ||
  fail "invalid --project: $PROJECT_NAME (use lowercase letters, digits, '-' or '_')"
[[ "$API_USER" =~ ^[0-9]+:[0-9]+$ ]] ||
  fail "invalid --api-user: $API_USER (expected numeric UID:GID)"

API_UID="${API_USER%%:*}"
API_GID="${API_USER#*:}"

case "$PROFILE" in
  small)
    # Calibrated against 2h soak peaks (~220 MiB API / ~474 MiB PG / ~14 MiB Valkey)
    # while keeping transient burst headroom for PDF compilation and workspace imports.
    API_MEM_LIMIT="2g"
    API_MEM_SWAP="2560m"
    PG_MEM_LIMIT="1g"
    PG_MEM_SWAP="1536m"
    VALKEY_MEM_LIMIT="512m"
    VALKEY_MEM_SWAP="768m"
    ;;
  standard)
    API_MEM_LIMIT="6g"
    API_MEM_SWAP="8g"
    PG_MEM_LIMIT="4g"
    PG_MEM_SWAP="5g"
    VALKEY_MEM_LIMIT="2g"
    VALKEY_MEM_SWAP="3g"
    ;;
  *)
    fail "unknown --profile '$PROFILE' (expected 'small' or 'standard')"
    ;;
esac

probe_host_for_bind() {
  case "$1" in
    0.0.0.0|::|"[::]"|"") printf '127.0.0.1\n' ;;
    *) printf '%s\n' "$1" ;;
  esac
}

PROBE_HOST="$(probe_host_for_bind "$BIND_HOST")"
DATA_DIR="$STATE_DIR/data"
RUNTIME_CONFIG_DIR="$STATE_DIR/runtime-config"
STYLE_DIR="$STATE_DIR/runtime-style"
TEMPLATE_DIR="$STATE_DIR/templates"
SECRETS_DIR="$STATE_DIR/secrets"
PG_PASSWORD_FILE="$SECRETS_DIR/postgres_password"
CRYPTO_KEY_FILE="$SECRETS_DIR/crypto_private_key"

file_mode() {
  if stat -c '%a' "$1" >/dev/null 2>&1; then
    stat -c '%a' "$1"
  else
    stat -f '%Lp' "$1"
  fi
}

file_owner() {
  if stat -c '%u:%g' "$1" >/dev/null 2>&1; then
    stat -c '%u:%g' "$1"
  else
    stat -f '%u:%g' "$1"
  fi
}

verify_release_identities() {
  local asset_root="$1"
  local web_id="$asset_root/deployment/release-identities/web.json"
  local admin_id="$asset_root/deployment/release-identities/admin.json"
  [[ -f "$web_id" ]] || fail "missing materialized web release identity: $web_id"
  [[ -f "$admin_id" ]] || fail "missing materialized admin release identity: $admin_id"
  local web_ver admin_ver web_rev admin_rev
  web_ver="$(sed -n 's/.*"clientVersion"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$web_id" | head -n 1)"
  admin_ver="$(sed -n 's/.*"clientVersion"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$admin_id" | head -n 1)"
  web_rev="$(sed -n 's/.*"revision"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$web_id" | head -n 1)"
  admin_rev="$(sed -n 's/.*"revision"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$admin_id" | head -n 1)"
  [[ -n "$web_ver" && "$web_ver" == "$admin_ver" && -n "$web_rev" && "$web_rev" == "$admin_rev" ]] ||
    fail "Web/Admin release.json identity mismatch (web=${web_ver}@${web_rev}, admin=${admin_ver}@${admin_rev})"
  pass "release.json identity matches: version=${web_ver} revision=${web_rev}"
}

probe_stack_once() {
  local base="http://${PROBE_HOST}:${FRONTEND_PORT}"
  local health_body ready_resp ready_code ready_body admin_code admin_body
  health_body="$(curl -fsS --max-time 5 "${base}/health" 2>/dev/null || true)"
  [[ "$health_body" == "ok" ]] || return 1

  ready_resp="$(curl -sS --max-time 5 -w $'\n%{http_code}' "${base}/ready" 2>/dev/null || true)"
  ready_code="$(printf '%s\n' "$ready_resp" | tail -n 1)"
  ready_body="$(printf '%s\n' "$ready_resp" | sed '$d')"
  [[ "$ready_code" == "200" ]] && printf '%s' "$ready_body" | grep -q '"status":"ready"' || return 1

  admin_body="$(curl -sS --max-time 5 -w $'\n%{http_code}' "${base}/adminfrontend/" 2>/dev/null || true)"
  admin_code="$(printf '%s\n' "$admin_body" | tail -n 1)"
  [[ "$admin_code" == "200" ]] && printf '%s' "$admin_body" | grep -qi '<html' || return 1
  return 0
}

if [[ "$MODE" == "check" ]]; then
  [[ -f "$ENV_FILE" ]] || fail "no Myoxus .env found at $ENV_FILE (pass --state-dir <dir>)"
  FRONTEND_ASSET_ROOT="$(read_env_value "$ENV_FILE" MYOXUS_FRONTEND_ASSET_ROOT)"
  [[ -n "$FRONTEND_ASSET_ROOT" && -d "$FRONTEND_ASSET_ROOT" ]] ||
    fail "materialized frontend directory missing: ${FRONTEND_ASSET_ROOT:-unset}"
  for secret in "$PG_PASSWORD_FILE" "$CRYPTO_KEY_FILE"; do
    [[ -f "$secret" && -s "$secret" ]] || fail "secret file missing or empty: $secret"
    mode="$(file_mode "$secret")"
    [[ "$mode" == "600" ]] || fail "secret file $secret has mode $mode, expected 600"
  done
  pass "secrets present with mode 0600"
  verify_release_identities "$FRONTEND_ASSET_ROOT"
  COMPOSE_SELFHOST="$FRONTEND_ASSET_ROOT/deployment/docker-compose.selfhost.yml"
  COMPOSE_REGISTRY="$FRONTEND_ASSET_ROOT/deployment/docker-compose.registry.yml"
  [[ -f "$COMPOSE_SELFHOST" && -f "$COMPOSE_REGISTRY" ]] ||
    fail "bundled Compose files missing in $FRONTEND_ASSET_ROOT/deployment/"
  docker compose --env-file "$ENV_FILE" -f "$COMPOSE_SELFHOST" -f "$COMPOSE_REGISTRY" ps
  probe_stack_once || fail "health/readiness/admin probe failed on http://${PROBE_HOST}:${FRONTEND_PORT}"
  pass "stack is healthy and ready on http://${PROBE_HOST}:${FRONTEND_PORT} (profile=${PROFILE})"
  exit 0
fi

[[ -n "$SERVER_TAG" ]] || fail "specify --version <tag> (or --server-tag <tag>)"
[[ -n "$FRONTEND_TAG" ]] || fail "specify --version <tag> (or --frontend-tag <tag>)"

if [[ "$MODE" == "upgrade" && ! -f "$ENV_FILE" ]]; then
  fail "--upgrade requires an existing installation at $ENV_FILE"
fi

# Sanitize tag into a safe path component for version-bound frontend materialization.
SAFE_FRONTEND_DIR_TAG="$(printf '%s' "$FRONTEND_TAG" | tr -c 'A-Za-z0-9._-' '_')"
FRONTEND_ASSET_ROOT="$STATE_DIR/frontends/$SAFE_FRONTEND_DIR_TAG"
SERVER_IMAGE="${IMAGE_PREFIX}/myoxus:${SERVER_TAG}"
WEB_IMAGE="${IMAGE_PREFIX}/myoxus-web-frontend:${FRONTEND_TAG}"
ADMIN_IMAGE="${IMAGE_PREFIX}/myoxus-admin-frontend:${FRONTEND_TAG}"

generate_secret_hex() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  else
    od -An -N32 -tx1 /dev/urandom | tr -d ' \n'
  fi
}

ensure_owner() {
  local target="$1" mode="$2"
  local current_owner
  current_owner="$(file_owner "$target")"
  if [[ "$current_owner" == "$API_UID:$API_GID" ]]; then
    if [[ -n "$mode" ]]; then
      chmod "$mode" "$target"
    fi
    return 0
  fi
  if [[ "$EUID" -eq 0 ]]; then
    chown "$API_UID:$API_GID" "$target"
    [[ -z "$mode" ]] || chmod "$mode" "$target"
    return 0
  fi
  # Non-root hosts where current UID != API_UID repair ownership via Alpine so
  # operators never need interactive sudo prompts for container bind mounts.
  docker run --rm -v "$target:/target" alpine:3.20 sh -ec \
    "chown $API_UID:$API_GID /target${mode:+ && chmod $mode /target}" >/dev/null
}

info "Preparing state directory: $STATE_DIR (profile=${PROFILE}, project=${PROJECT_NAME})"
mkdir -p \
  "$DATA_DIR/storage" \
  "$DATA_DIR/logs" \
  "$DATA_DIR/git-sync" \
  "$RUNTIME_CONFIG_DIR" \
  "$STYLE_DIR" \
  "$TEMPLATE_DIR" \
  "$STATE_DIR/frontends"
(umask 077 && mkdir -p "$SECRETS_DIR")

# Preserve existing runtime-config/local.yaml and secrets across re-runs and upgrades.
if [[ ! -e "$RUNTIME_CONFIG_DIR/local.yaml" ]]; then
  printf '{}\n' >"$RUNTIME_CONFIG_DIR/local.yaml"
fi

for secret in "$PG_PASSWORD_FILE" "$CRYPTO_KEY_FILE"; do
  if [[ ! -e "$secret" ]]; then
    (
      umask 077
      generate_secret_hex >"$secret"
    )
    info "Generated new secret: $secret"
  else
    [[ -s "$secret" ]] || fail "existing secret file is empty: $secret"
    info "Preserving existing secret: $secret"
  fi
  ensure_owner "$secret" 0600
done

ensure_owner "$DATA_DIR" ""
ensure_owner "$DATA_DIR/storage" ""
ensure_owner "$DATA_DIR/logs" ""
ensure_owner "$DATA_DIR/git-sync" ""
ensure_owner "$RUNTIME_CONFIG_DIR" ""
ensure_owner "$RUNTIME_CONFIG_DIR/local.yaml" ""
ensure_owner "$STYLE_DIR" ""
chmod 0755 "$STYLE_DIR" "$STATE_DIR/frontends"

# Locate bundled materializer; if running standalone without sibling scripts,
# extract the deployment bundle from the target Web static OCI artifact.
MATERIALIZER="$SCRIPT_DIR/materialize-static-artifacts.sh"
if [[ ! -x "$MATERIALIZER" ]]; then
  if [[ "$PULL" == true ]]; then
    info "Pulling Web static artifact to extract deployment bundle: $WEB_IMAGE"
    docker pull "$WEB_IMAGE"
  fi
  TEMP_BUNDLE_DIR="$(mktemp -d)"
  TEMP_CONTAINER="$(docker create "$WEB_IMAGE" /__myoxus_static_artifact_only__)"
  docker cp "$TEMP_CONTAINER:/myoxus-artifact/deployment/." - |
    tar --extract --file - --directory "$TEMP_BUNDLE_DIR" --no-same-owner
  docker rm "$TEMP_CONTAINER" >/dev/null
  TEMP_CONTAINER=""
  chmod +x "$TEMP_BUNDLE_DIR"/*.sh "$TEMP_BUNDLE_DIR"/nginx/*.sh
  MATERIALIZER="$TEMP_BUNDLE_DIR/materialize-static-artifacts.sh"
fi

MATERIALIZE_ARGS=(
  --web-image "$WEB_IMAGE"
  --admin-image "$ADMIN_IMAGE"
  --output "$FRONTEND_ASSET_ROOT"
  --runtime-style-dir "$STYLE_DIR"
)
if [[ "$PULL" == true ]]; then
  MATERIALIZE_ARGS+=(--pull)
fi
"$MATERIALIZER" "${MATERIALIZE_ARGS[@]}"
verify_release_identities "$FRONTEND_ASSET_ROOT"

# Consume the Compose topology and template helper from the newly materialized
# release so upgrades automatically adopt the target release's deployment files.
DEPLOY_DIR="$FRONTEND_ASSET_ROOT/deployment"
COMPOSE_SELFHOST="$DEPLOY_DIR/docker-compose.selfhost.yml"
COMPOSE_REGISTRY="$DEPLOY_DIR/docker-compose.registry.yml"
PREPARE_TEMPLATES="$DEPLOY_DIR/prepare-templates.sh"
chmod +x "$PREPARE_TEMPLATES" "$DEPLOY_DIR/nginx/render-basepath-nginx.sh"

if [[ "$PULL" == true ]]; then
  info "Pulling server image: $SERVER_IMAGE"
  docker pull "$SERVER_IMAGE"
fi

info "Preparing server templates in $TEMPLATE_DIR"
"$PREPARE_TEMPLATES" --server-image "$SERVER_IMAGE" --output "$TEMPLATE_DIR"

# Write .env atomically with restricted permissions; never embed secret values.
TMP_ENV="$(mktemp "$STATE_DIR/.env.tmp.XXXXXX")"
chmod 0600 "$TMP_ENV"
cat >"$TMP_ENV" <<EOF
# Generated by Myoxus quickstart-selfhost.sh (profile=${PROFILE})
COMPOSE_PROJECT_NAME=${PROJECT_NAME}
MYOXUS_MEMORY_PROFILE=${PROFILE}
MYOXUS_IMAGE_PREFIX=${IMAGE_PREFIX}
MYOXUS_SERVER_IMAGE_TAG=${SERVER_TAG}
MYOXUS_FRONTEND_IMAGE_TAG=${FRONTEND_TAG}
MYOXUS_SERVER_ORIGIN=${ORIGIN}
MYOXUS_FRONTEND_BIND_HOST=${BIND_HOST}
MYOXUS_FRONTEND_PORT=${FRONTEND_PORT}
MYOXUS_API_USER=${API_USER}
MYOXUS_DATA_DIR=${DATA_DIR}
MYOXUS_RUNTIME_CONFIG_DIR=${RUNTIME_CONFIG_DIR}
MYOXUS_STYLE_HOST_DIR=${STYLE_DIR}
MYOXUS_TEMPLATE_HOST_DIR=${TEMPLATE_DIR}
MYOXUS_FRONTEND_ASSET_ROOT=${FRONTEND_ASSET_ROOT}
MYOXUS_POSTGRES_PASSWORD_FILE=${PG_PASSWORD_FILE}
MYOXUS_CRYPTO_PRIVATE_KEY_FILE=${CRYPTO_KEY_FILE}
MYOXUS_API_MEMORY_LIMIT=${API_MEM_LIMIT}
MYOXUS_API_MEMORY_SWAP_LIMIT=${API_MEM_SWAP}
POSTGRES_MEMORY_LIMIT=${PG_MEM_LIMIT}
POSTGRES_MEMORY_SWAP_LIMIT=${PG_MEM_SWAP}
VALKEY_MEMORY_LIMIT=${VALKEY_MEM_LIMIT}
VALKEY_MEMORY_SWAP_LIMIT=${VALKEY_MEM_SWAP}
EOF
mv -f "$TMP_ENV" "$ENV_FILE"

if [[ "$PULL" == true ]]; then
  info "Pulling supporting Compose runtime images"
  docker compose --env-file "$ENV_FILE" -f "$COMPOSE_SELFHOST" -f "$COMPOSE_REGISTRY" \
    pull postgres valkey frontend
fi

info "Starting Myoxus Compose stack"
docker compose --env-file "$ENV_FILE" -f "$COMPOSE_SELFHOST" -f "$COMPOSE_REGISTRY" \
  up -d --no-build
# Atomic frontend materialization replaces the host directory inode. Recreate
# the stateless Nginx container so it binds the newly materialized root and
# picks up any recreated API container address.
docker compose --env-file "$ENV_FILE" -f "$COMPOSE_SELFHOST" -f "$COMPOSE_REGISTRY" \
  up -d --no-build --no-deps --force-recreate frontend

info "Waiting up to ${WAIT_SECONDS}s for /health, /ready, and /adminfrontend/ ..."
deadline=$((SECONDS + WAIT_SECONDS))
while true; do
  if probe_stack_once; then
    break
  fi
  if [[ "$SECONDS" -ge "$deadline" ]]; then
    echo "[FAIL] Myoxus did not become ready within ${WAIT_SECONDS}s" >&2
    docker compose --env-file "$ENV_FILE" -f "$COMPOSE_SELFHOST" -f "$COMPOSE_REGISTRY" ps >&2 || true
    docker compose --env-file "$ENV_FILE" -f "$COMPOSE_SELFHOST" -f "$COMPOSE_REGISTRY" logs --tail=50 api frontend >&2 || true
    exit 1
  fi
  sleep 2
done

pass "Myoxus is healthy and ready!"
cat <<EOF

Next steps:
  1. First-time admin setup: ${ORIGIN%/}/adminfrontend/setup
  2. Sign in to Myoxus Web:  ${ORIGIN%/}/

Deployment summary:
  Profile:       ${PROFILE} (API ${API_MEM_LIMIT}/${API_MEM_SWAP}, PostgreSQL ${PG_MEM_LIMIT}/${PG_MEM_SWAP}, Valkey ${VALKEY_MEM_LIMIT}/${VALKEY_MEM_SWAP})
  Listener:      http://${BIND_HOST}:${FRONTEND_PORT} (PostgreSQL, Valkey, and API stay internal to Compose)
  State root:    ${STATE_DIR}
  Compose env:   ${ENV_FILE}
  Check status:  $0 --check --state-dir "${STATE_DIR}"
  Upgrade later: $0 --upgrade --version <new-tag> --state-dir "${STATE_DIR}"
EOF
