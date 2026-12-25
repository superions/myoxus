#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
PLAYWRIGHT_CONFIG_REL="tests/client/adminfrontend/e2e/playwright.config.ts"
PLAYWRIGHT_CONFIG="$REPO_ROOT/$PLAYWRIGHT_CONFIG_REL"
COMPOSE_FILE="$REPO_ROOT/build/server/docker-compose.selfhost.yml"
DEV_OVERRIDE_FILE="$REPO_ROOT/build/server/docker-compose.dev-override.yml"
COMPOSE_ARGS=(-f "$COMPOSE_FILE" -f "$DEV_OVERRIDE_FILE")
DOCKER_IMAGE="mcr.microsoft.com/playwright:v$(node -p "require('@playwright/test/package.json').version")-noble"

FRESH_PROJECT=""
FRESH_DIR=""

cleanup_fresh_setup() {
  if [ -n "$FRESH_PROJECT" ]; then
    docker compose -p "$FRESH_PROJECT" "${COMPOSE_ARGS[@]}" down -v --remove-orphans >/dev/null 2>&1 || true
    FRESH_PROJECT=""
  fi
  if [ -n "$FRESH_DIR" ] && [ -d "$FRESH_DIR" ]; then
    rm -rf "$FRESH_DIR" || true
    FRESH_DIR=""
  fi
}

needs_fresh_setup_instance() {
  if [ -n "${E2E_SETUP_FRONTEND_BASE_URL:-}" ]; then
    return 1
  fi
  local saw_spec_arg=0
  local arg
  for arg in "$@"; do
    case "$arg" in
      -*) continue ;;
    esac
    if [[ "$arg" == *auth-visual-smoke* || "$arg" == *design* ]]; then
      return 0
    fi
    if [[ "$arg" == *.spec.* || "$arg" == */* ]]; then
      saw_spec_arg=1
    fi
  done
  [ "$saw_spec_arg" -eq 0 ]
}

start_fresh_setup_instance() {
  local profile_path="${MYOXUS_RUNTIME_PROFILE:-}"
  if [ -z "$profile_path" ] && [ -f "$HOME/.local/state/myoxus/server/runtime-profile.json" ]; then
    profile_path="$HOME/.local/state/myoxus/server/runtime-profile.json"
  fi

  local profile_project="server"
  local fresh_frontend_root="$REPO_ROOT/build/server/runtime-frontends/current"
  local fresh_template_dir="$REPO_ROOT/build/server/templates"
  local fresh_postgres_image="${POSTGRES_IMAGE:-pgvector/pgvector:pg18}"
  local fresh_postgres_data_mount="${POSTGRES_DATA_MOUNT:-}"
  local fresh_valkey_image="${VALKEY_IMAGE:-${REDIS_IMAGE:-valkey/valkey:9}}"
  local fresh_nginx_image="${MYOXUS_NGINX_IMAGE:-nginx/nginx-unprivileged:stable-alpine}"

  if [ -n "$profile_path" ] && [ -f "$profile_path" ]; then
    local profile_checkout=""
    while IFS='=' read -r key value; do
      case "$key" in
        CHECKOUT) profile_checkout="$value" ;;
        PROJECT) [ -n "$value" ] && profile_project="$value" ;;
        FRONTEND_ROOT) [ -n "$value" ] && fresh_frontend_root="$value" ;;
        TEMPLATE_DIR) [ -n "$value" ] && fresh_template_dir="$value" ;;
        POSTGRES_IMAGE) [ -n "$value" ] && fresh_postgres_image="$value" ;;
        POSTGRES_DATA_MOUNT) [ -n "$value" ] && fresh_postgres_data_mount="$value" ;;
        VALKEY_IMAGE) [ -n "$value" ] && fresh_valkey_image="$value" ;;
        NGINX_IMAGE) [ -n "$value" ] && fresh_nginx_image="$value" ;;
      esac
    done < <(
      node -e '
        const fs = require("node:fs");
        const p = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
        const env = p.environment || {};
        console.log("CHECKOUT=" + (p.checkout || ""));
        console.log("PROJECT=" + (p.project || ""));
        console.log("FRONTEND_ROOT=" + (env.MYOXUS_FRONTEND_ASSET_ROOT || ""));
        console.log("TEMPLATE_DIR=" + (env.MYOXUS_TEMPLATE_HOST_DIR || ""));
        console.log("POSTGRES_IMAGE=" + (env.POSTGRES_IMAGE || ""));
        console.log("POSTGRES_DATA_MOUNT=" + (env.POSTGRES_DATA_MOUNT || ""));
        console.log("VALKEY_IMAGE=" + (env.VALKEY_IMAGE || env.REDIS_IMAGE || ""));
        console.log("NGINX_IMAGE=" + (env.MYOXUS_NGINX_IMAGE || ""));
      ' "$profile_path"
    )
    if [ -z "${MYOXUS_RUNTIME_PROFILE:-}" ] && [ "$profile_checkout" = "$REPO_ROOT" ]; then
      export MYOXUS_RUNTIME_PROFILE="$profile_path"
    fi
  fi

  local fresh_api_image="${MYOXUS_API_IMAGE:-}"
  if [ -z "$fresh_api_image" ]; then
    fresh_api_image="$(docker inspect --format='{{.Config.Image}}' "${profile_project}-api-1" 2>/dev/null || printf 'myoxus-api:local')"
  fi

  local ports
  ports="$(node -e '
    const net = require("node:net");
    const alloc = () => new Promise((resolve, reject) => {
      const s = net.createServer();
      s.unref();
      s.on("error", reject);
      s.listen(0, "127.0.0.1", () => {
        const port = s.address().port;
        s.close((err) => err ? reject(err) : resolve(port));
      });
    });
    Promise.all([alloc(), alloc(), alloc(), alloc()]).then((ps) => console.log(ps.join(" ")));
  ')"
  local fresh_pg_port fresh_valkey_port fresh_api_port fresh_frontend_port
  read -r fresh_pg_port fresh_valkey_port fresh_api_port fresh_frontend_port <<<"$ports"

  FRESH_PROJECT="myoxus-admin-fresh-$$"
  FRESH_DIR="$(mktemp -d "${TMPDIR:-/tmp}/myoxus-admin-fresh.XXXXXX")"
  chmod 0755 "$FRESH_DIR"
  trap cleanup_fresh_setup EXIT INT TERM

  mkdir -p \
    "$FRESH_DIR/data/storage" \
    "$FRESH_DIR/data/logs" \
    "$FRESH_DIR/data/git-sync" \
    "$FRESH_DIR/runtime-config" \
    "$FRESH_DIR/style" \
    "$FRESH_DIR/runtime-secrets" \
    "$FRESH_DIR/qa"
  cp -a "$REPO_ROOT/client/branding/." "$FRESH_DIR/style/"
  chmod -R a+rX "$FRESH_DIR/style" "$FRESH_DIR/qa"
  chmod 0700 "$FRESH_DIR/runtime-secrets"
  printf '{}\n' >"$FRESH_DIR/runtime-config/local.yaml"
  umask 077
  printf 'myoxus' >"$FRESH_DIR/runtime-secrets/postgres_password"
  node -e 'process.stdout.write(require("node:crypto").randomBytes(32).toString("hex"))' \
    >"$FRESH_DIR/runtime-secrets/crypto_private_key"
  chmod 600 "$FRESH_DIR/runtime-secrets/postgres_password" "$FRESH_DIR/runtime-secrets/crypto_private_key"
  umask 022

  echo "[INFO] starting ephemeral fresh setup instance (${FRESH_PROJECT}) on http://127.0.0.1:${fresh_frontend_port}" >&2
  if [ -z "$fresh_postgres_data_mount" ]; then
    case "$fresh_postgres_image" in
      *pg16*|*pg17*|:16*|:17*) fresh_postgres_data_mount="/var/lib/postgresql/data" ;;
      *) fresh_postgres_data_mount="/var/lib/postgresql" ;;
    esac
  fi

  POSTGRES_IMAGE="$fresh_postgres_image" \
  POSTGRES_DATA_MOUNT="$fresh_postgres_data_mount" \
  VALKEY_IMAGE="$fresh_valkey_image" \
  REDIS_IMAGE="$fresh_valkey_image" \
  MYOXUS_NGINX_IMAGE="$fresh_nginx_image" \
  MYOXUS_API_IMAGE="$fresh_api_image" \
  POSTGRES_PORT="$fresh_pg_port" \
  VALKEY_PORT="$fresh_valkey_port" \
  REDIS_PORT="$fresh_valkey_port" \
  MYOXUS_PUBLIC_PORT="$fresh_api_port" \
  MYOXUS_FRONTEND_PORT="$fresh_frontend_port" \
  MYOXUS_SERVER_ORIGIN="http://127.0.0.1:${fresh_frontend_port}" \
  MYOXUS_API_USER="$(id -u):$(id -g)" \
  MYOXUS_DATA_DIR="$FRESH_DIR/data" \
  MYOXUS_RUNTIME_CONFIG_DIR="$FRESH_DIR/runtime-config" \
  MYOXUS_STYLE_HOST_DIR="$FRESH_DIR/style" \
  MYOXUS_TEMPLATE_HOST_DIR="$fresh_template_dir" \
  MYOXUS_POSTGRES_PASSWORD_FILE="$FRESH_DIR/runtime-secrets/postgres_password" \
  MYOXUS_CRYPTO_PRIVATE_KEY_FILE="$FRESH_DIR/runtime-secrets/crypto_private_key" \
  MYOXUS_FRONTEND_ASSET_ROOT="$fresh_frontend_root" \
  MYOXUS_QA_ARTIFACT_DIR="$FRESH_DIR/qa" \
  COMPOSE_PROGRESS=quiet \
  docker compose -p "$FRESH_PROJECT" "${COMPOSE_ARGS[@]}" up -d --no-build >/dev/null 2>&1

  local attempt
  for attempt in $(seq 1 45); do
    if curl -fsS "http://127.0.0.1:${fresh_api_port}/health" >/dev/null 2>&1 \
      && curl -fsS "http://127.0.0.1:${fresh_frontend_port}/health" >/dev/null 2>&1; then
      export E2E_SETUP_FRONTEND_BASE_URL="http://127.0.0.1:${fresh_frontend_port}"
      echo "[INFO] fresh setup instance healthy at ${E2E_SETUP_FRONTEND_BASE_URL}" >&2
      return 0
    fi
    sleep 2
  done

  echo "[FAIL] ephemeral fresh setup instance did not become healthy within 90s" >&2
  docker compose -p "$FRESH_PROJECT" "${COMPOSE_ARGS[@]}" logs --tail 40 api frontend >&2 || true
  exit 1
}

run_docker() {
  local extra_env=()
  if [ -n "${E2E_SETUP_FRONTEND_BASE_URL:-}" ]; then
    extra_env+=(-e "E2E_SETUP_FRONTEND_BASE_URL=${E2E_SETUP_FRONTEND_BASE_URL}")
  fi
  if [ -n "${MYOXUS_RUNTIME_PROFILE:-}" ]; then
    extra_env+=(-e "MYOXUS_RUNTIME_PROFILE=${MYOXUS_RUNTIME_PROFILE}")
  fi
  docker run --rm \
    --network host \
    --ipc=host \
    -u "$(id -u):$(id -g)" \
    -e HOME=/tmp \
    -e PLAYWRIGHT_BROWSERS_PATH=/ms-playwright \
    "${extra_env[@]}" \
    -v "$REPO_ROOT:/work" \
    -w /work \
    "$DOCKER_IMAGE" \
    npx playwright test --config "$PLAYWRIGHT_CONFIG_REL" --reporter=list "$@"
}

cd "$REPO_ROOT"

if needs_fresh_setup_instance "$@"; then
  start_fresh_setup_instance
fi

if ! node <<'NODE'
const { chromium } = require('@playwright/test');
const executable = chromium.executablePath();
const { spawnSync } = require('node:child_process');
const result = spawnSync('ldd', [executable], { encoding: 'utf8' });
process.exit(result.status === 0 && !/not found/.test(result.stdout + result.stderr) ? 0 : 1);
NODE
then
  echo "[WARN] host Playwright browser has missing shared libraries; running ${DOCKER_IMAGE}" >&2
  run_docker "$@"
  exit $?
fi

if npx playwright test --config "$PLAYWRIGHT_CONFIG" --reporter=list "$@" \
  2> >(tee /tmp/myoxus-admin-playwright-stderr.log >&2); then
  exit 0
fi

if grep -E "error while loading shared libraries|Host system is missing dependencies|browserType.launch" /tmp/myoxus-admin-playwright-stderr.log >/dev/null 2>&1; then
  echo "[WARN] host Playwright runner cannot launch the browser; retrying in ${DOCKER_IMAGE}" >&2
  run_docker "$@"
  exit $?
fi

exit 1
