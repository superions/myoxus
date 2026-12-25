#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
# The Debian ci-build owner hosts the isolated stack for all native jobs.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../../.."
export DESKTOP_IP=127.0.0.1 DESKTOP_ORIGIN=https://127.0.0.1
compose() {
  timeout 300 docker compose --project-name "$DESKTOP_PROJECT" \
    -f build/server/docker-compose.test.yml -f build/server/docker-compose.desktop-test.yml "$@"
}
remove_stack() {
  [[ "$DESKTOP_PROJECT" =~ ^myoxus-product-[1-9][0-9]*-[a-f0-9]{16}$ ]] || return 1
  [[ "$DESKTOP_ROOT" == "/var/tmp/$DESKTOP_PROJECT" && ! -L "$DESKTOP_ROOT" ]] || return 1
  if [[ ! -e "$DESKTOP_ROOT" ]]; then return; fi
  test -O "$DESKTOP_ROOT" && test -f "$DESKTOP_ROOT/$DESKTOP_PROJECT" || return 1
  compose down --volumes --timeout 20 || return 1
  if docker image inspect "$DESKTOP_PROJECT-api" >/dev/null 2>&1; then
    docker image rm "$DESKTOP_PROJECT-api" || return 1
  fi
  rm -rf -- "$DESKTOP_ROOT"
}
# Recover orphans after a hard runner stop. A running gateway expires before
# this fallback and a normal job (including failure) always tears down earlier.
if [[ "$1" == reap ]]; then
  for root in /var/tmp/myoxus-product-*; do
    [[ -d "$root" && -O "$root" && ! -L "$root" ]] || continue
    export DESKTOP_PROJECT="${root##*/}" DESKTOP_ROOT="$root"
    [[ -f "$root/$DESKTOP_PROJECT" ]] || continue
    if (( $(date +%s) - $(stat -c %Y "$root/$DESKTOP_PROJECT") > 90000 )); then remove_stack; fi
  done
  exit
fi
[[ "$GITHUB_RUN_ID" =~ ^[1-9][0-9]*$ ]]
prefix="myoxus-product-$GITHUB_RUN_ID-"
case "$1" in
  down)
    export DESKTOP_PROJECT="${MYOXUS_PRODUCT_STACK_ID:?}"
    [[ "$DESKTOP_PROJECT" == "$prefix"* ]]
    export DESKTOP_ROOT="/var/tmp/$DESKTOP_PROJECT"
    remove_stack
    exit ;;
  up) ;;
  *) exit 2 ;;
esac
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
DESKTOP_PROJECT="$prefix$(openssl rand -hex 8)"
export DESKTOP_PROJECT DESKTOP_ROOT="/var/tmp/$DESKTOP_PROJECT"
mkdir "$DESKTOP_ROOT"
touch "$DESKTOP_ROOT/$DESKTOP_PROJECT"
trap remove_stack EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir "$DESKTOP_ROOT"/{api,tls}
printf 'myoxus_test' >"$DESKTOP_ROOT/api/postgres"
openssl rand -hex 32 | tr -d '\n' >"$DESKTOP_ROOT/api/crypto"
# Container images own their service UIDs. The parent stays owner-only.
chmod 755 "$DESKTOP_ROOT/api"
chmod 444 "$DESKTOP_ROOT"/api/*
version() {
  node build/scripts/release/write-release-identity.mjs --repo "$PWD" --role "$1" --revision "$GITHUB_SHA" --print-version
}
timeout 3600 docker build --build-arg "GITHUB_SHA=$GITHUB_SHA" \
  --build-arg "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:?}" --build-arg "MYOXUS_SERVER_VERSION=$(version server)" \
  -t "$DESKTOP_PROJECT-api" -f build/server/Dockerfile .
timeout 1200 docker build --build-arg "GITHUB_SHA=$GITHUB_SHA" \
  --build-arg "MYOXUS_CLIENT_VERSION=$(version web)" --output "type=local,dest=$DESKTOP_ROOT" -f build/web/Dockerfile .
# Select the LAN interface actually used to reach the private Forgejo.
DESKTOP_IP="$(ip -4 route get "$(getent ahostsv4 git.blume29.de | awk 'NR==1 {print $1}')" | awk '{for(i=1;i<NF;i++) if ($i=="src") print $(i+1)}')"
[[ "$DESKTOP_IP" =~ ^(10\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.) ]]
tls="$DESKTOP_ROOT/tls"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
  -days 1 -subj "/CN=$DESKTOP_PROJECT" -addext "subjectAltName=IP:$DESKTOP_IP" \
  -keyout "$tls/key" -out "$tls/certificate"
sed -e 's@listen 3010;@listen 3010 ssl; ssl_certificate /run/desktop/certificate; ssl_certificate_key /run/desktop/key;@' \
    -e "/add_header X-Frame-Options/a\\    add_header X-Myoxus-Test-Environment-Id $DESKTOP_PROJECT always;" \
    "$DESKTOP_ROOT/myoxus-artifact/deployment/nginx/myoxus.conf" >"$tls/nginx.conf"
# Non-root Nginx (UID 101) reads only the bind-mounted TLS and artifact trees;
# the parent DESKTOP_ROOT remains owner-only (0700).
chmod 755 "$tls"
chmod 444 "$tls/key" "$tls/certificate" "$tls/nginx.conf"
chmod -R a+rX "$DESKTOP_ROOT/myoxus-artifact"
compose up -d frontend
DESKTOP_ORIGIN="https://$(compose port frontend 3010)"
[[ "$DESKTOP_ORIGIN" == "https://$DESKTOP_IP:"* ]]
compose up -d --wait --wait-timeout 150 api
password="Mx9-$(openssl rand -hex 24)"
if [[ -n "${CI:-}" ]]; then echo "::add-mask::$password"; fi
printf '%s\n' "$password" | timeout 75 bash build/scripts/test/seed-test-users.sh --desktop-product "$(docker inspect -f '{{.Id}}' "$(compose ps -q api)")"
touch "$tls/seeded"
chmod 444 "$tls/seeded"
for i in {1..20}; do
  if curl --silent --fail --cacert "$tls/certificate" --max-time 3 "$DESKTOP_ORIGIN/ready" >/dev/null; then break; fi
  sleep 1
done
NODE_EXTRA_CA_CERTS="$tls/certificate" MYOXUS_PRODUCT_STACK_ID="$DESKTOP_PROJECT" \
  MYOXUS_API_URL="$DESKTOP_ORIGIN" MYOXUS_FRONTEND_URL="$DESKTOP_ORIGIN" \
  node build/scripts/ci/verify-desktop-stack.mjs
{
  echo "origin=$DESKTOP_ORIGIN"
  echo "fixture=$DESKTOP_PROJECT"
  echo "certificate=$(base64 -w0 "$tls/certificate")"
  echo "password=$password"
} >>"$GITHUB_OUTPUT"
trap - EXIT
