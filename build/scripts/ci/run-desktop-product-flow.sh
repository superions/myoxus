#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
set -euo pipefail
umask 077
root="$(mktemp -d)"
trap 'rm -rf -- "$root"' EXIT
node -e 'require("node:fs").writeFileSync(process.argv[1], Buffer.from(process.env.MYOXUS_PRODUCT_CERTIFICATE, "base64"), {flag:"wx"})' "$root/server.pem"
unset MYOXUS_PRODUCT_CERTIFICATE
NODE_EXTRA_CA_CERTS="$root/server.pem"
if command -v cygpath >/dev/null; then NODE_EXTRA_CA_CERTS="$(cygpath -aw "$NODE_EXTRA_CA_CERTS")"; fi
export NODE_EXTRA_CA_CERTS
node build/scripts/ci/verify-desktop-stack.mjs
build/scripts/test/run.sh --suite desktop.electron.runtime --include-manual --strict
