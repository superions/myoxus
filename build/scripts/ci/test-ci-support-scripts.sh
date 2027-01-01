#!/usr/bin/env bash
# Fast fixture tests for the small CI helper scripts.

set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)"
tmpdir="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$tmpdir"' EXIT

cd "$REPO_ROOT"

node --test build/scripts/ci/scan-server-dependencies.test.mjs
node --test build/scripts/ci/test-dev-stop-ownership.mjs
node --test build/scripts/ci/test-clean-roots.mjs build/scripts/ci/test-prepare-development-checkout.mjs build/scripts/ci/test-runtime-profile.mjs build/scripts/ci/test-distribution-version-reservations.mjs
bash build/scripts/release/test-publish-github-mirror.sh

section() {
  echo "==> Testing $*"
}

expect_failure() {
  local label="$1"
  shift
  local stdout="$tmpdir/${label}.out"
  local stderr="$tmpdir/${label}.log"

  set +e
  (
    set -e
    "$@"
  ) >"$stdout" 2>"$stderr"
  local exit_code=$?
  set -e
  expect_failure_exit_code="$exit_code"

  if [ "$exit_code" -eq 0 ]; then
    echo "Expected failure succeeded unexpectedly: $label" >&2
    cat "$stdout" >&2
    cat "$stderr" >&2
    exit 1
  fi
}

section "public source correspondence preserves the build identity"
node --input-type=module - "$tmpdir" <<'NODE'
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { readSourceProvenance, applySourceToSbom } from "./build/scripts/release/source-correspondence.mjs";
const revision = "1".repeat(40), commit = "2".repeat(40), sha256 = "3".repeat(64);
const file = `${process.argv[2]}/release-provenance.json`;
const report = { schemaVersion: 1, revision, sourceArchive: { sha256 }, publicSource: {
  repository: "https://github.com/superions/myoxus", commit,
  archive: { url: "https://github.com/superions/myoxus/releases/download/v1.0.0/source.tar", sha256 },
}};
writeFileSync(file, JSON.stringify(report));
const source = readSourceProvenance(file, revision);
const bom = applySourceToSbom({ metadata: { component: {} } }, revision, source);
assert.equal(bom.metadata.component.properties[0].value, revision);
assert.equal(bom.metadata.component.externalReferences[0].url, `${source.repository}/tree/${commit}`);
assert.throws(() => readSourceProvenance(file, commit), /build revision/);
report.sourceArchive.sha256 = "4".repeat(64);
writeFileSync(file, JSON.stringify(report));
assert.throws(() => readSourceProvenance(file, revision), /archive digest/);
report.sourceArchive.sha256 = sha256;
delete report.publicSource.archive;
report.publicSource.tree = "5".repeat(40);
writeFileSync(file, JSON.stringify(report));
const gitSource = readSourceProvenance(file, revision);
assert.equal(gitSource.tree, "5".repeat(40));
const gitBom = applySourceToSbom({ metadata: { component: {} } }, revision, gitSource);
assert.equal(gitBom.metadata.component.externalReferences[1].url, `${gitSource.repository}/archive/${commit}.tar.gz`);
assert.equal(gitBom.metadata.component.externalReferences[1].hashes, undefined);
report.publicSource.commit = revision;
writeFileSync(file, JSON.stringify(report));
assert.throws(() => readSourceProvenance(file, revision), /distinct public commit/);
NODE

section "automatic container patch selection"
version_fixture="$tmpdir/container-versions"
version_remote="$tmpdir/container-versions.git"
mkdir -p "$version_fixture/server"
printf '{"version":"1.2.3"}\n' >"$version_fixture/package.json"
printf '[workspace.package]\nversion = "1.2.4"\n' >"$version_fixture/server/Cargo.toml"
git init --quiet "$version_fixture"
git -C "$version_fixture" add .
git -C "$version_fixture" -c user.name=Fixture -c user.email=fixture@example.invalid \
  commit --quiet -m fixture
git clone --quiet --bare "$version_fixture" "$version_remote"
git -C "$version_fixture" tag server-v1.2.8
git -C "$version_fixture" tag clients-v99.0.0
git --git-dir="$version_remote" -c user.name=Fixture -c user.email=fixture@example.invalid \
  tag -a frontends-v1.2.10 -m fixture
select_container_version() {
  bash -c 'source "$1"; cd "$2"; REMOTE="$3"; resolve_release_version "${4:-}"' \
    bash "$REPO_ROOT/build/scripts/release/release-containers.sh" \
    "$version_fixture" "$version_remote" "${1:-}"
}
test "$(select_container_version)" = 1.2.11
test "$(select_container_version 1.2.12)" = 1.2.12
expect_failure archived-container-version select_container_version 0.41.18
expect_failure archived-client-version node build/scripts/release/check-archived-version.mjs clients 0.41.19
expect_failure reserved-remote-container-version select_container_version 1.2.10
expect_failure reserved-local-container-version select_container_version 1.2.8
grep -q 'already reserved' "$tmpdir/reserved-remote-container-version.log"
grep -q 'already reserved' "$tmpdir/reserved-local-container-version.log"
test -z "$(git -C "$version_fixture" status --porcelain)"
printf '{"version":"1.3.0"}\n' >"$version_fixture/package.json"
test "$(select_container_version)" = 1.3.1
printf '{"version":"1.2.10"}\n' >"$version_fixture/package.json"
printf '[workspace.package]\nversion = "1.2.10"\n' >"$version_fixture/server/Cargo.toml"
test "$(select_container_version 1.2.10)" = 1.2.10
expect_failure unavailable-container-remote \
  bash -c 'source "$1"; cd "$2"; REMOTE="$2/missing.git"; resolve_release_version' \
  bash "$REPO_ROOT/build/scripts/release/release-containers.sh" "$version_fixture"

mkdir -p "$version_fixture/build/scripts/release"
cp build/scripts/release/release.sh "$version_fixture/build/scripts/release/"
printf '#!/usr/bin/env bash\nprintf "<%%s>\\n" "$@"\n' \
  >"$version_fixture/build/scripts/release/release-containers.sh"
chmod +x "$version_fixture/build/scripts/release/release-containers.sh"
test "$(bash "$version_fixture/build/scripts/release/release.sh" containers)" = $'<release>\n<--target>\n<containers>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" containers 1.2.12)" = $'<release>\n<1.2.12>\n<--target>\n<containers>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" server)" = $'<release>\n<--target>\n<all>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" server rpm)" = $'<release>\n<--target>\n<rpm>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" server 1.2.12 deb)" = $'<release>\n<1.2.12>\n<--target>\n<deb>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" packages)" = $'<release>\n<--target>\n<packages>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" packages rpm)" = $'<release>\n<--target>\n<rpm>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" packages 1.2.12 rpm)" = $'<release>\n<1.2.12>\n<--target>\n<rpm>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" verify-containers 1.2.12)" = $'<verify>\n<1.2.12>\n<--target>\n<containers>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" verify-server 1.2.12 rpm)" = $'<verify>\n<1.2.12>\n<--target>\n<rpm>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" server --forgejo-only)" = $'<release>\n<--target>\n<all>\n<--forgejo-only>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" publish-github 1.2.12)" = $'<publish-github>\n<1.2.12>\n<--target>\n<all>'
test "$(bash "$version_fixture/build/scripts/release/release.sh" publish-github 1.2.12 containers)" = $'<publish-github>\n<1.2.12>\n<--target>\n<containers>'
cp "$version_fixture/build/scripts/release/release-containers.sh" "$version_fixture/build/scripts/release/release-clients.sh"
test "$(bash "$version_fixture/build/scripts/release/release.sh" clients)" = $'<release>\n<>\n<clients>'
expect_failure extra-container-version \
  bash "$version_fixture/build/scripts/release/release.sh" containers 1.2.12 1.2.13
expect_failure invalid-package-target \
  bash "$version_fixture/build/scripts/release/release.sh" packages containers
expect_failure missing-verification-version \
  bash "$version_fixture/build/scripts/release/release.sh" verify-containers

section "frontend release gate ownership"
release_gate="build/scripts/server/release-gate-frontend.sh"
if grep -q 'run-frontend-journey-tests' "$release_gate"; then
  echo "Frontend release gate restored the removed legacy journey runner." >&2
  exit 1
fi
if grep -Eq '(phase2_complete_test|admin_endpoints|graphql_admin_compat|graphql_admin_db_backing|graphql_workspace|workspace_docs_rest_compat|graphql_comments)' "$release_gate"; then
  echo "Frontend release gate restored obsolete per-file API test targets." >&2
  exit 1
fi

section "policy documentation workflow bootstrap"
policy_docs_workflow=".forgejo/workflows/policy-docs.yml"
grep -Fq 'node build/scripts/ci/generate-security-policy.mjs --check' \
  "$policy_docs_workflow"
if grep -Fq 'yarn security:policy:check' "$policy_docs_workflow"; then
  echo "Policy documentation workflow requires an unavailable Yarn install state." >&2
  exit 1
fi

section "security policy in the automatic release commit"
# The generator owns the exact bytes; pre-commit formatting must not rewrite it.
node --input-type=module <<'NODE'
import assert from "node:assert/strict";
import { getFileInfo } from "prettier";
assert.equal((await getFileInfo("SECURITY.md", { ignorePath: ".prettierignore" })).ignored, true);
NODE
policy_fixture="$tmpdir/policy-release"
mkdir -p "$policy_fixture/build/scripts/ci" "$policy_fixture/docs" \
  "$policy_fixture/server/crates/api/src"
mkdir -p "$policy_fixture/build/scripts/release"
cp build/scripts/release/check-archived-version.mjs build/scripts/release/archived-release-reservations.json "$policy_fixture/build/scripts/release/"
cat >"$policy_fixture/build/scripts/release/refresh-source-inventories.mjs" <<'JS'
import fs from 'node:fs';
import path from 'node:path';
for (const file of ['server/provenance/components.json', 'client/REUSE.toml', 'client/provenance/components.json', 'virgultum/provenance/sources.json', 'virgultum/provenance/licenses.json']) {
  fs.mkdirSync(path.dirname(file), {recursive:true});
  fs.writeFileSync(file, '{}\n');
}
JS
cp build/scripts/ci/generate-security-policy.mjs "$policy_fixture/build/scripts/ci/"
cp docs/security-policy.json "$policy_fixture/docs/"
cp SECURITY.md "$policy_fixture/"
printf '{"version":"1.2.3"}\n' >"$policy_fixture/package.json"
printf '[workspace]\nmembers = ["crates/api"]\nresolver = "3"\n[workspace.package]\nversion = "1.2.3"\n' \
  >"$policy_fixture/server/Cargo.toml"
printf '[package]\nname = "myoxus-api"\nversion.workspace = true\nedition = "2024"\n' \
  >"$policy_fixture/server/crates/api/Cargo.toml"
touch "$policy_fixture/server/crates/api/src/lib.rs"
printf 'version = 4\n\n[[package]]\nname = "myoxus-api"\nversion = "1.2.3"\n' \
  >"$policy_fixture/server/Cargo.lock"
node "$policy_fixture/build/scripts/ci/generate-security-policy.mjs"
git init --quiet --initial-branch=wip "$policy_fixture"
git -C "$policy_fixture" config user.name Fixture
git -C "$policy_fixture" config user.email fixture@example.invalid
git -C "$policy_fixture" add .
git -C "$policy_fixture" commit --quiet -m fixture
# Preparation must be read-only even when a different version is requested.
bash -c '
  source "$1"
  REPO_ROOT="$2"
  verify_release_contract() { node build/scripts/ci/generate-security-policy.mjs --check; }
  main prepare
  git diff --exit-code
' bash "$REPO_ROOT/build/scripts/release/release-containers.sh" "$policy_fixture"
expect_failure preparation-version-bump \
  bash -c 'source "$1"; REPO_ROOT="$2"; main prepare 1.3.0' \
  bash "$REPO_ROOT/build/scripts/release/release-containers.sh" "$policy_fixture"
test -z "$(git -C "$policy_fixture" status --porcelain)"

mkdir -p "$policy_fixture/client/apps/electron"
printf '{"version":"1.2.3"}\n' > "$policy_fixture/client/apps/electron/package.json"
bash -c '
  source "$1"
  REPO_ROOT="$2"
  cd "$REPO_ROOT"
  verify_contract() { test "$1" = 1.2.3; }
  main prepare
' bash "$REPO_ROOT/build/scripts/release/release-clients.sh" "$policy_fixture"
expect_failure desktop-preparation-version-bump \
  bash -c 'source "$1"; REPO_ROOT="$2"; cd "$REPO_ROOT"; main prepare 1.3.0' \
  bash "$REPO_ROOT/build/scripts/release/release-clients.sh" "$policy_fixture"
grep -Fq '"1.2.3"' "$policy_fixture/client/apps/electron/package.json"
test "$(bash -c 'source "$1"; REPO_ROOT="$2"; REMOTE="$3"; cd "$2"; resolve_release_version' \
  bash "$REPO_ROOT/build/scripts/release/release-clients.sh" "$policy_fixture" "$version_remote")" = 1.2.4
git -C "$policy_fixture" add client/apps/electron/package.json
git -C "$policy_fixture" commit --quiet -m desktop-fixture

# Run the real automatic publication/version/staging path; only external services and the
# unrelated package-declaration checks are replaced in this tiny workspace.
bash -c '
  source "$1"
  REPO_ROOT="$2"
  REMOTE="$3"
  sync_release_branch() { :; }
  verify_release_contract() { node build/scripts/ci/generate-security-policy.mjs --check; }
  publish_release_refs() { git show HEAD:SECURITY.md | cmp - SECURITY.md; }
  dispatch_release_pipeline() { test "$1" = all && test "$2" = 1.2.11; }
  verify_release_outputs() { test "$1" = all && test "$2" = 1.2.11; }
  publish_github_release() { test "$1" = all && test "$2" = 1.2.11 && printf 'published-github\n' > "$REPO_ROOT/.github-published"; }
  main release
  test -f "$REPO_ROOT/.github-published"
  rm -f "$REPO_ROOT/.github-published"
' bash "$REPO_ROOT/build/scripts/release/release-containers.sh" \
  "$policy_fixture" "$version_remote"
grep -Fq 'release is **1.2.11**.' "$policy_fixture/SECURITY.md"
grep -Fq '| 1.2.x | Yes |' "$policy_fixture/SECURITY.md"
test -z "$(git -C "$policy_fixture" status --porcelain)"
printf 'stale policy\n' >"$policy_fixture/SECURITY.md"
expect_failure stale-prepared-release-policy \
  bash -c 'source "$1"; cd "$2"; verify_release_contract 1.2.11' \
  bash "$REPO_ROOT/build/scripts/release/release-containers.sh" "$policy_fixture"
grep -Fq 'SECURITY.md is stale' "$tmpdir/stale-prepared-release-policy.log"

section "container env resolution"
fixture_release="1.2.3"
env_file="$tmpdir/github-env"
GITHUB_ENV="$env_file" \
  VERSION_INPUT="Feature/PDF V2+Release" \
  PUBLISH_CONTAINERS_REQUESTED=false \
  PUBLISH_CONTAINERS_EXPLICIT=false \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q '^RELEASE_REF=feature-pdf-v2-release$' "$env_file"
grep -q '^TAG_PREFIX=local/myoxus$' "$env_file"
grep -q '^PUBLISH_CONTAINERS=false$' "$env_file"
PUBLISH_CONTAINERS=false bash build/scripts/ci/login-container-registry.sh >/dev/null
env_file="$tmpdir/wip-publish-env"
GITHUB_ENV="$env_file" \
  VERSION_INPUT=publish-wip \
  GITHUB_REF_NAME=publish-wip \
  REGISTRY=registry.example.invalid \
  PUBLISH_CONTAINERS_REQUESTED=true \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q '^RELEASE_REF=wip$' "$env_file"
grep -q '^TAG_PREFIX=registry.example.invalid/myoxus$' "$env_file"
grep -q '^REGISTRY_OWNER=myoxus$' "$env_file"
grep -q '^PUBLISH_CONTAINERS=true$' "$env_file"
for invalid_registry in \
  'https://registry.example.invalid' \
  'registry.example.invalid/myoxus' \
  'registry.example.invalid/roekvar-lab/affine-fork' \
  'user@registry.example.invalid'; do
  label="invalid-registry-$(printf '%s' "$invalid_registry" | tr -c 'A-Za-z0-9' '-')"
  expect_failure "$label" \
    env GITHUB_ENV="$tmpdir/${label}.env" \
    VERSION_INPUT=publish-wip \
    REGISTRY="$invalid_registry" \
    PUBLISH_CONTAINERS_REQUESTED=true \
    bash build/scripts/ci/resolve-container-image-env.sh
  grep -q 'only a registry host and optional port' "$tmpdir/${label}.log"
done
expect_failure release-script-nested-registry \
  env MYOXUS_REGISTRY=registry.example.invalid/owner \
  bash build/scripts/release/release-containers.sh check 1.2.3
grep -q 'only a registry host and optional port' "$tmpdir/release-script-nested-registry.log"
env_file="$tmpdir/server-release-env"
GITHUB_ENV="$env_file" \
  VERSION_INPUT="server-v${fixture_release}" \
  RELEASE_COMPONENT=server \
  REGISTRY=registry.example.invalid \
  PUBLISH_CONTAINERS_REQUESTED=true \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q "^RELEASE_REF=${fixture_release}$" "$env_file"
env_file="$tmpdir/frontends-release-env"
GITHUB_ENV="$env_file" \
  VERSION_INPUT="frontends-v${fixture_release}" \
  RELEASE_COMPONENT=frontends \
  REGISTRY=registry.example.invalid \
  PUBLISH_CONTAINERS_REQUESTED=true \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q "^RELEASE_REF=${fixture_release}$" "$env_file"
expect_failure mismatched-release-component \
  env GITHUB_ENV="$tmpdir/mismatched-release-env" \
  VERSION_INPUT="server-v${fixture_release}" \
  RELEASE_COMPONENT=frontends \
  REGISTRY=registry.example.invalid \
  PUBLISH_CONTAINERS_REQUESTED=true \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q 'RELEASE_COMPONENT=server' "$tmpdir/mismatched-release-component.log"
expect_failure tag-publish-without-registry \
  env GITHUB_ENV="$tmpdir/tag-publish-env" \
  VERSION_INPUT=wip \
  GITHUB_REF_NAME=publish-wip \
  PUBLISH_CONTAINERS_REQUESTED=true \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q 'MYOXUS_REGISTRY secret' "$tmpdir/tag-publish-without-registry.log"
expect_failure publish-env \
  env GITHUB_ENV="$tmpdir/publish-env" \
  VERSION_INPUT="" \
  GITHUB_REF_NAME="" \
  REGISTRY=registry.example.invalid \
  PUBLISH_CONTAINERS_REQUESTED=true \
  bash build/scripts/ci/resolve-container-image-env.sh
grep -q 'Manual container publishing requires a version input' "$tmpdir/publish-env.log"
expect_failure publish-registry \
  env PUBLISH_CONTAINERS=true \
  bash build/scripts/ci/login-container-registry.sh
grep -q 'MYOXUS_REGISTRY secret' "$tmpdir/publish-registry.log"
expect_failure publish-user \
  env PUBLISH_CONTAINERS=true \
  REGISTRY=registry.example.invalid \
  bash build/scripts/ci/login-container-registry.sh
grep -q 'MYOXUS_REGISTRY_USER secret' "$tmpdir/publish-user.log"
expect_failure publish-password \
  env PUBLISH_CONTAINERS=true \
  REGISTRY=registry.example.invalid \
  REGISTRY_USER=myoxus-ci \
  bash build/scripts/ci/login-container-registry.sh
grep -q 'MYOXUS_REGISTRY_PASSWORD secret' "$tmpdir/publish-password.log"

section "container development export preflight"
expect_failure publishing-development-export env \
  DOCKERFILE=build/server/Dockerfile IMAGE=myoxus ARTIFACT=server \
  TAG_PREFIX=local GITHUB_SHA=0123456789abcdef0123456789abcdef01234567 \
  PUBLISH_CONTAINERS=true EXPORT_DEVELOPMENT_IMAGE=true \
  bash build/scripts/ci/build-container-image.sh
test "$expect_failure_exit_code" -eq 2
grep -q 'Development image export requires non-publishing mode' "$tmpdir/publishing-development-export.log"
expect_failure malformed-development-export env \
  DOCKERFILE=build/server/Dockerfile IMAGE=myoxus ARTIFACT=server \
  TAG_PREFIX=local GITHUB_SHA=0123456789abcdef0123456789abcdef01234567 \
  PUBLISH_CONTAINERS=false EXPORT_DEVELOPMENT_IMAGE=maybe \
  bash build/scripts/ci/build-container-image.sh
test "$expect_failure_exit_code" -eq 2
grep -q 'EXPORT_DEVELOPMENT_IMAGE must be true or false' "$tmpdir/malformed-development-export.log"

section "container build evidence"
fixture_evidence_version="1.2.3"
fixture_evidence_revision="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
fixture_stale_revision="bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
fixture_local_digest="sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
fixture_registry_digest="sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"

write_container_evidence_fixture() {
  local directory="$1"
  local role="$2"
  local revision="$3"
  local publish_mode="$4"
  node - \
    "$directory" \
    "$role" \
    "$revision" \
    "$fixture_evidence_version" \
    "$publish_mode" \
    "$fixture_local_digest" \
    "$fixture_registry_digest" <<'NODE'
const { mkdirSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");

const [directory, role, revision, version, publishMode, localDigest, registryDigest] =
  process.argv.slice(2);
const titles = {
  server: "Myoxus Server",
  web: "Myoxus Web static artifact",
  admin: "Myoxus Admin static artifact",
};
mkdirSync(directory, { recursive: true });
const image = {
  Id: localDigest,
  RepoDigests:
    publishMode === "true"
      ? [`registry.example.invalid/myoxus/${role}@${registryDigest}`]
      : [],
  Config: {
    Labels: {
      "org.opencontainers.image.title": titles[role],
      "org.opencontainers.image.version": version,
      "org.opencontainers.image.revision": revision,
      "org.opencontainers.image.source": "https://github.com/superions/myoxus",
    },
  },
};
writeFileSync(
  join(directory, `${role}-image-inspect.json`),
  `${JSON.stringify([image], null, 2)}\n`,
);
if (role === "server") {
  writeFileSync(
    join(directory, "server-os-packages.tsv"),
    "base-files\t1.0\tamd64\n",
  );
  const digest = publishMode === "true" ? registryDigest : localDigest;
  const sbom = {
    bomFormat: "CycloneDX",
    specVersion: "1.5",
    metadata: {
      component: {
        type: "container",
        version,
        properties: [
          { name: "myoxus:git-revision", value: revision },
          {
            name: "myoxus:oci-digest-kind",
            value:
              publishMode === "true" ? "registry-manifest" : "local-image",
          },
          { name: "myoxus:oci-digest", value: digest },
        ],
      },
    },
  };
  writeFileSync(
    join(directory, "server-oci.cdx.json"),
    `${JSON.stringify(sbom, null, 2)}\n`,
  );
} else {
  const identity = {
    schemaVersion: 1,
    role,
    clientVersion: version,
    editorVersion: version,
    revision,
  };
  writeFileSync(
    join(directory, `${role}-release.json`),
    `${JSON.stringify(identity, null, 2)}\n`,
  );
}
NODE
}

for role in server web admin; do
  evidence_dir="$tmpdir/container-evidence-${role}"
  write_container_evidence_fixture \
    "$evidence_dir" "$role" "$fixture_evidence_revision" false
  node build/scripts/ci/verify-container-build-evidence.mjs \
    --evidence-dir "$evidence_dir" \
    --role "$role" \
    --revision "$fixture_evidence_revision" \
    --version "$fixture_evidence_version" \
    --publish-mode false >/dev/null
  bash build/scripts/ci/write-artifact-manifest.sh "$evidence_dir"
  bash build/scripts/ci/write-sha256sums.sh "$evidence_dir"
  node build/scripts/ci/verify-container-build-evidence.mjs \
    --evidence-dir "$evidence_dir" \
    --role "$role" \
    --revision "$fixture_evidence_revision" \
    --version "$fixture_evidence_version" \
    --publish-mode false >/dev/null
  bash build/scripts/ci/verify-artifact-manifest.sh "$evidence_dir" >/dev/null
  bash build/scripts/ci/verify-sha256sums.sh "$evidence_dir" >/dev/null
done

for role in server web admin; do
  evidence_dir="$tmpdir/container-evidence-publish-${role}"
  write_container_evidence_fixture \
    "$evidence_dir" "$role" "$fixture_evidence_revision" true
  node build/scripts/ci/verify-container-build-evidence.mjs \
    --evidence-dir "$evidence_dir" \
    --role "$role" \
    --revision "$fixture_evidence_revision" \
    --version "$fixture_evidence_version" \
    --publish-mode true >/dev/null
done

evidence_dir="$tmpdir/container-evidence-digest-leak"
write_container_evidence_fixture \
  "$evidence_dir" web "$fixture_evidence_revision" true
expect_failure container-evidence-no-publish-digest \
  node build/scripts/ci/verify-container-build-evidence.mjs \
  --evidence-dir "$evidence_dir" \
  --role web \
  --revision "$fixture_evidence_revision" \
  --version "$fixture_evidence_version" \
  --publish-mode false
grep -q 'no-publish evidence claims a registry digest' \
  "$tmpdir/container-evidence-no-publish-digest.log"

evidence_dir="$tmpdir/container-evidence-stale"
write_container_evidence_fixture \
  "$evidence_dir" admin "$fixture_stale_revision" false
expect_failure container-evidence-stale-revision \
  node build/scripts/ci/verify-container-build-evidence.mjs \
  --evidence-dir "$evidence_dir" \
  --role admin \
  --revision "$fixture_evidence_revision" \
  --version "$fixture_evidence_version" \
  --publish-mode false
grep -q 'revision' "$tmpdir/container-evidence-stale-revision.log"

evidence_dir="$tmpdir/container-evidence-extra"
write_container_evidence_fixture \
  "$evidence_dir" web "$fixture_evidence_revision" false
printf '{"fixture":true}\n' >"$evidence_dir/release-provenance.json"
node build/scripts/ci/verify-container-build-evidence.mjs \
  --evidence-dir "$evidence_dir" \
  --role web \
  --revision "$fixture_evidence_revision" \
  --version "$fixture_evidence_version" \
  --publish-mode false >/dev/null

fake_docker_bin="$tmpdir/container-build-bin"
fake_docker_log="$tmpdir/container-build-docker.log"
mkdir -p "$fake_docker_bin"
cat >"$fake_docker_bin/docker" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"$FAKE_DOCKER_LOG"
if [ "$1 ${2:-}" = "buildx build" ]; then
  for argument in "$@"; do
    case "$argument" in
      type=local,dest=*)
        cache_destination="${argument#type=local,dest=}"
        cache_destination="${cache_destination%%,*}"
        mkdir -p "$cache_destination"
        ;;
    esac
  done
elif [ "$1 ${2:-}" = "image inspect" ]; then
  if [ "${3:-}" = --format ]; then
    case "$4" in
      '{{.Id}}') printf 'sha256:%064d\n' 0 | tr 0 e ;;
      *) printf 'registry.example.invalid/myoxus/myoxus-web-frontend@sha256:%064d\n' 0 ;;
    esac
    exit 0
  fi
  node - "$GITHUB_SHA" "$FAKE_PRODUCT_VERSION" <<'NODE'
const [revision, version] = process.argv.slice(2);
process.stdout.write(`${JSON.stringify([{
  Id: `sha256:${"e".repeat(64)}`,
  RepoDigests: [],
  Config: { Labels: {
    "org.opencontainers.image.title": "Myoxus Web static artifact",
    "org.opencontainers.image.version": version,
    "org.opencontainers.image.revision": revision,
    "org.opencontainers.image.source": "https://github.com/superions/myoxus",
  } },
}], null, 2)}\n`);
NODE
elif [ "$1" = "create" ]; then
  printf 'fixture-container\n'
elif [ "$1" = "cp" ]; then
  destination="${@: -1}"
  node - "$destination" "$FAKE_PRODUCT_VERSION" <<'NODE'
const { writeFileSync } = require("node:fs");
const [destination, version] = process.argv.slice(2);
writeFileSync(destination, `${JSON.stringify({
  schemaVersion: 1,
  role: "web",
  clientVersion: version,
  editorVersion: version,
  revision: process.env.FAKE_VALID_REVISION ?? "ffffffffffffffffffffffffffffffffffffffff",
}, null, 2)}\n`);
NODE
elif [ "$1" = push ]; then
  [ "${FAKE_UPLOAD_FAIL:-false}" != true ] || exit 42
elif [ "$1" = pull ]; then
  exit 1
elif [ "$1" = "rm" ] || [ "$1 ${2:-}" = "image rm" ]; then
  :
else
  echo "unexpected fake docker invocation: $*" >&2
  exit 2
fi
SH
chmod +x "$fake_docker_bin/docker"
cleanup_fixture_evidence="dist/ci-fixture-container-cleanup-$$"
mkdir -p "$cleanup_fixture_evidence"
printf 'stale\n' >"$cleanup_fixture_evidence/stale.txt"
fixture_build_revision="$(git rev-parse HEAD)"
fixture_product_version="$(node -p "require('./package.json').version")"
expect_failure container-build-cleanup-safe-failure \
  env \
  PATH="$fake_docker_bin:$PATH" \
  DOCKERFILE=build/web/Dockerfile \
  IMAGE=myoxus-web-frontend \
  ARTIFACT=web-frontend \
  TAG_PREFIX=local/myoxus \
  GITHUB_SHA="$fixture_build_revision" \
  PUBLISH_CONTAINERS=false \
  CONTAINER_EVIDENCE_DIR="$cleanup_fixture_evidence" \
  CI_RUNNER_CACHE="$tmpdir/container-build-cache" \
  CI_BUILDKIT_CACHE_MIN_FREE_GIB=0 \
  FAKE_DOCKER_LOG="$fake_docker_log" \
  FAKE_PRODUCT_VERSION="$fixture_product_version" \
  bash build/scripts/ci/build-container-image.sh
if ! grep -q 'release.json revision mismatch' \
  "$tmpdir/container-build-cleanup-safe-failure.log"; then
  cat "$tmpdir/container-build-cleanup-safe-failure.log" >&2
  exit 1
fi
test ! -e "$cleanup_fixture_evidence/stale.txt"
grep -q '^buildx build --pull ' "$fake_docker_log"
grep -q '^image rm ' "$fake_docker_log"
grep -q '^rm fixture-container$' "$fake_docker_log"
test ! -e "$tmpdir/container-build-cache/buildkit/web-frontend-new"
rm -rf -- "$cleanup_fixture_evidence"

section "resume retained image after an upload failure without building"
recovery_fixture_cache="$tmpdir/upload-recovery-cache"
recovery_fixture_evidence="dist/ci-fixture-upload-recovery-$$"
recovery_fixture_summary="$tmpdir/upload-recovery-summary.md"
recovery_environment=(
  env PATH="$fake_docker_bin:$PATH"
  DOCKERFILE=build/web/Dockerfile IMAGE=myoxus-web-frontend ARTIFACT=web-frontend
  TAG_PREFIX=local/myoxus GITHUB_SHA="$fixture_build_revision"
  PUBLISH_CONTAINERS=true CONTAINER_EVIDENCE_DIR="$recovery_fixture_evidence"
  CI_RUNNER_CACHE="$recovery_fixture_cache" CI_BUILDKIT_CACHE_MIN_FREE_GIB=0
  GITHUB_STEP_SUMMARY="$recovery_fixture_summary"
  FORGEJO_STEP_SUMMARY="$recovery_fixture_summary"
  FAKE_DOCKER_LOG="$tmpdir/upload-recovery-docker.log"
  FAKE_PRODUCT_VERSION="$fixture_product_version" FAKE_VALID_REVISION="$fixture_build_revision"
)
expect_failure container-upload-failure "${recovery_environment[@]}" FAKE_UPLOAD_FAIL=true \
  bash build/scripts/ci/build-container-image.sh
test "$expect_failure_exit_code" -eq 42
receipt="$recovery_fixture_cache/container-recovery/web-frontend/$fixture_build_revision/image-id"
test -s "$receipt"
! grep -q '^image rm ' "$tmpdir/upload-recovery-docker.log"
"${recovery_environment[@]}" CONTAINER_BUILD_MODE=publish-only \
  bash build/scripts/ci/build-container-image.sh
test ! -f "$receipt"
test "$(grep -c '^buildx build ' "$tmpdir/upload-recovery-docker.log")" -eq 1
grep -q 'Existing image reused: `true`' "$recovery_fixture_summary"
expect_failure container-publish-only-missing "${recovery_environment[@]}" CONTAINER_BUILD_MODE=publish-only \
  bash build/scripts/ci/build-container-image.sh
grep -q 'publish-only will not build' "$tmpdir/container-publish-only-missing.log"
test "$(grep -c '^buildx build ' "$tmpdir/upload-recovery-docker.log")" -eq 1
rm -rf -- "$recovery_fixture_evidence"

section "native release dispatch, retry and cargo mtime cache"
node --input-type=module <<'NODE'
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  buildDispatchInputs,
  runContainerOperation,
  selectRetryJobs,
} from "./build/scripts/release/forgejo-container-release.mjs";
import { prepareCargoSourceMtimes } from "./build/scripts/ci/sync-cargo-source-mtimes.mjs";

const revision = "a".repeat(40);
const calls = [];
await runContainerOperation(["retry", "frontends", "1.2.3", revision], async (apiPath, body) => {
  calls.push([apiPath, body]);
  if (apiPath.includes("/actions/runs?")) return { workflow_runs: [{
    id: 123, workflow_id: "release-linux.yml", commit_sha: revision,
    prettyref: "frontends-v1.2.3", status: "failure", html_url: "fixture",
  }] };
  if (apiPath.endsWith("/jobs")) return [
    { id: 1, name: "Frontend image (web-frontend)", status: "failure", attempt: 1 },
    { id: 2, name: "Frontend image (admin-frontend)", status: "success", attempt: 1 },
    { id: 3, name: "Accept and promote container images", status: "skipped", attempt: 1 },
  ];
  assert.equal(apiPath, "/api/v1/repos/myoxus/myoxus/actions/jobs/1/rerun");
  return null;
});
assert.deepEqual(calls.filter(([, body]) => body !== undefined).map(([apiPath]) => apiPath),
  ["/api/v1/repos/myoxus/myoxus/actions/jobs/1/rerun"]);

assert.deepEqual(buildDispatchInputs("all", "1.2.3"), {
  release_target: "all",
  server_version: "1.2.3",
  frontend_version: "1.2.3",
  build_server: "true",
  build_frontends: "true",
  publish_containers: "true",
});
assert.deepEqual(buildDispatchInputs("containers", "1.2.3"), {
  release_target: "containers",
  server_version: "1.2.3",
  frontend_version: "1.2.3",
  build_server: "true",
  build_frontends: "true",
  publish_containers: "true",
});
for (const pkgTarget of ["packages", "deb", "rpm"]) {
  assert.deepEqual(buildDispatchInputs(pkgTarget, "1.2.3"), {
    release_target: pkgTarget,
    server_version: "1.2.3",
    frontend_version: "",
    build_server: "true",
    build_frontends: "false",
    publish_containers: "false",
  });
}

assert.deepEqual(
  selectRetryJobs([
    { id: 1, name: "Container preflight", status: "success" },
    { id: 2, name: "Compile server binaries", status: "success" },
    { id: 3, name: "Server image", status: "success" },
    { id: 4, name: "Native server packages", status: "success" },
    { id: 5, name: "Install native server deb", status: "success" },
    { id: 6, name: "Install native server rpm", status: "failure" },
    { id: 7, name: "Retain accepted server packages for publication", status: "skipped" },
  ], "all").map((j) => j.id),
  [6],
);
assert.deepEqual(
  selectRetryJobs([
    { id: 1, name: "Container preflight", status: "success" },
    { id: 2, name: "Compile server binaries", status: "failure" },
    { id: 3, name: "Server image", status: "skipped" },
  ], "all").map((j) => j.id),
  [2],
);

const githubPublishCalls = [];
await runContainerOperation(["publish-github", "all", "1.2.3", revision, "wip", "Release notes"], async (apiPath, body) => {
  githubPublishCalls.push([apiPath, body]);
  if (apiPath.includes("/actions/runs?")) return { workflow_runs: [] };
  if (apiPath.includes("publish-github-release.yml/dispatches")) {
    assert.equal(body.ref, "wip");
    assert.deepEqual(body.inputs, {
      mode: "release",
      version: "1.2.3",
      notes: "Release notes",
      native_packages: "all",
    });
    return { id: 1111, html_url: "https://git.blume29.de/myoxus/myoxus/actions/runs/1111" };
  }
  throw new Error(`unexpected ${apiPath}`);
});
assert.equal(githubPublishCalls.filter(([, body]) => body !== undefined).length, 1);

const dispatchCalls = [];
await runContainerOperation(["dispatch", "rpm", "1.2.3", revision], async (apiPath, body) => {
  dispatchCalls.push([apiPath, body]);
  if (apiPath.includes("/actions/runs?")) return { workflow_runs: [] };
  if (apiPath.includes("/dispatches")) {
    assert.equal(body.ref, "server-v1.2.3");
    assert.equal(body.inputs.release_target, "rpm");
    assert.equal(body.inputs.publish_containers, "false");
    return { id: 999, html_url: "https://git.blume29.de/myoxus/myoxus/actions/runs/999" };
  }
  throw new Error(`unexpected ${apiPath}`);
});
assert.equal(dispatchCalls.filter(([, body]) => body !== undefined).length, 1);

const recoverCalls = [];
await runContainerOperation(["recover-packages", "packages", "1.2.3", revision, "wip"], async (apiPath, body) => {
  recoverCalls.push([apiPath, body]);
  if (apiPath.includes("/actions/runs?")) return { workflow_runs: [] };
  if (apiPath.includes("recover-native-packages.yml/dispatches")) {
    assert.equal(body.ref, "wip");
    assert.deepEqual(body.inputs, {
      version: "1.2.3",
      source_revision: revision,
      package_formats: "all",
    });
    return { id: 1001, html_url: "https://git.blume29.de/myoxus/myoxus/actions/runs/1001" };
  }
  throw new Error(`unexpected ${apiPath}`);
});
assert.equal(recoverCalls.filter(([, body]) => body !== undefined).length, 1);

await runContainerOperation(["verify-native", "packages", "1.2.3", revision, "wip"], async (apiPath) => {
  if (apiPath.includes("workflow_id=release-linux.yml")) return { workflow_runs: [{
    id: 900, workflow_id: "release-linux.yml", commit_sha: revision,
    prettyref: "server-v1.2.3", status: "failure",
    event_payload: JSON.stringify({ inputs: { release_target: "all" } }),
  }] };
  if (apiPath.includes("workflow_id=recover-native-packages.yml")) return { workflow_runs: [{
    id: 1001, workflow_id: "recover-native-packages.yml", commit_sha: "b".repeat(40),
    prettyref: "wip", status: "success", html_url: "fixture-recover",
    event_payload: JSON.stringify({ inputs: { version: "1.2.3", source_revision: revision, package_formats: "all" } }),
  }] };
  if (apiPath.endsWith("/1001/jobs")) return [
    { id: 10, name: "Native server packages (no compile)", status: "success", attempt: 1 },
    { id: 11, name: "Retain accepted server packages for publication", status: "success", attempt: 1 },
  ];
  throw new Error(`unexpected ${apiPath}`);
});

const mtimeRoot = fs.mkdtempSync(path.join(os.tmpdir(), "myoxus-mtime-cache-"));
try {
  const vendorFile = path.join(mtimeRoot, "vendor.rs");
  const crateFile = path.join(mtimeRoot, "crate.rs");
  const statePath = path.join(mtimeRoot, "state.json");
  const pendingPath = path.join(mtimeRoot, "pending.json");
  fs.writeFileSync(vendorFile, "pub fn stable() {}\n");
  fs.writeFileSync(crateFile, "pub fn v1() {}\n");

  const cold = prepareCargoSourceMtimes({
    statePath,
    pendingPath,
    inputs: [vendorFile, crateFile],
    rustc: "rustc 1.90.0",
    nowMs: 1_700_000_000_000,
  });
  assert.equal(cold.cacheHit, false);
  assert.equal(cold.refreshed, 2);
  fs.renameSync(pendingPath, statePath);
  const vendorMtime1 = Math.floor(fs.statSync(vendorFile).mtimeMs / 1000);

  // Fresh checkout touches every file to a newer mtime, while only crateFile content changed.
  fs.writeFileSync(vendorFile, "pub fn stable() {}\n");
  fs.writeFileSync(crateFile, "pub fn v2() {}\n");
  fs.utimesSync(vendorFile, 1_700_000_500, 1_700_000_500);
  fs.utimesSync(crateFile, 1_700_000_500, 1_700_000_500);

  const warm = prepareCargoSourceMtimes({
    statePath,
    pendingPath,
    inputs: [vendorFile, crateFile],
    rustc: "rustc 1.90.0",
    nowMs: 1_700_000_500_000,
  });
  assert.equal(warm.cacheHit, true);
  assert.equal(warm.preserved, 1);
  assert.equal(warm.refreshed, 1);
  assert.equal(Math.floor(fs.statSync(vendorFile).mtimeMs / 1000), vendorMtime1);
  assert.ok(Math.floor(fs.statSync(crateFile).mtimeMs / 1000) > vendorMtime1);
  fs.renameSync(pendingPath, statePath);

  // Reverted file with an older filesystem mtime still gets strictly newer mtime.
  fs.writeFileSync(crateFile, "pub fn v1() {}\n");
  fs.utimesSync(crateFile, 1_600_000_000, 1_600_000_000);
  const reverted = prepareCargoSourceMtimes({
    statePath,
    pendingPath,
    inputs: [vendorFile, crateFile],
    rustc: "rustc 1.90.0",
    nowMs: 1_699_999_000_000,
  });
  assert.equal(reverted.preserved, 1);
  assert.equal(reverted.refreshed, 1);
  assert.ok(Math.floor(fs.statSync(crateFile).mtimeMs / 1000) > warm.maxMtimeSec);
} finally {
  fs.rmSync(mtimeRoot, { recursive: true, force: true });
}
NODE

section "container registry contract"
cat >"$tmpdir/registry-valid.json" <<'JSON'
[
  {"type":"container","name":"myoxus","version":"1.2.3"},
  {"type":"container","name":"myoxus-web-frontend","version":"1.2.3"},
  {"type":"container","name":"myoxus-admin-frontend","version":"1.2.3"}
]
JSON
node build/scripts/ci/verify-container-registry-contract.mjs \
  --registry-host registry.example.invalid \
  --owner myoxus \
  --stage inventory \
  --inventory-file "$tmpdir/registry-valid.json" \
  --evidence "$tmpdir/registry-evidence.json" >/dev/null
test -s "$tmpdir/registry-evidence.json"
cat >"$tmpdir/registry-nested.json" <<'JSON'
[
  {"type":"container","name":"affine-fork/myoxus","version":"1.2.3"},
  {"type":"container","name":"myoxus-web-frontend","version":"1.2.3"},
  {"type":"container","name":"myoxus-admin-frontend","version":"1.2.3"}
]
JSON
expect_failure registry-nested-package \
  node build/scripts/ci/verify-container-registry-contract.mjs \
  --registry-host registry.example.invalid \
  --owner myoxus \
  --stage inventory \
  --inventory-file "$tmpdir/registry-nested.json" \
  --evidence "$tmpdir/registry-nested-evidence.json"
grep -q 'Nested container package names are forbidden' "$tmpdir/registry-nested-package.log"
expect_failure registry-repair-without-confirmation \
  env REGISTRY_USER=fixture REGISTRY_PASSWORD=fixture \
  node build/scripts/ci/repair-container-registry.mjs \
  --registry-host registry.example.invalid \
  --owner myoxus \
  --evidence "$tmpdir/registry-repair.json"
grep -q 'exact CONFIRM_REGISTRY_REPAIR value' "$tmpdir/registry-repair-without-confirmation.log"
node --input-type=module - <<'NODE'
import { selectRepairCandidates } from "./build/scripts/ci/repair-container-registry.mjs";

const pseudoVersion = `sha256:${"d".repeat(64)}`;
const inventory = [
  { type: "container", name: "myoxus", version: "0.39.0" },
  { type: "container", name: "myoxus", version: "wip" },
  { type: "container", name: "myoxus", version: "a".repeat(40) },
  { type: "container", name: "myoxus", version: pseudoVersion },
  { type: "container", name: "myoxus-web-frontend", version: "0.39.0" },
  { type: "container", name: "myoxus-admin-frontend", version: "0.39.0" },
];
const candidates = selectRepairCandidates(inventory);
if (candidates.length !== 1 || candidates[0]?.version !== pseudoVersion) {
  throw new Error(`repair allowlist selected unexpected entries: ${JSON.stringify(candidates)}`);
}
let rejectedUnexpectedPackage = false;
try {
  selectRepairCandidates([
    ...inventory,
    { type: "container", name: "nested/myoxus", version: pseudoVersion },
  ]);
} catch (error) {
  rejectedUnexpectedPackage = String(error).includes("unexpected packages");
}
if (!rejectedUnexpectedPackage) {
  throw new Error("repair allowlist accepted an unexpected package");
}
NODE

section "container digest promotion"
mkdir -p "$tmpdir/bin"
cat >"$tmpdir/bin/docker" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
if [ "$1 ${2:-} ${3:-}" = "buildx imagetools inspect" ]; then
  reference="${*: -1}"
  if [[ "$reference" == *":${FAKE_COMMIT}" ]]; then
    printf '"%s"\n' "$FAKE_SOURCE_DIGEST"
  elif [ -f "$FAKE_DOCKER_STATE" ]; then
    printf '"%s"\n' "$FAKE_SOURCE_DIGEST"
  elif [ -n "${FAKE_PREVIOUS_DIGEST:-}" ]; then
    printf '"%s"\n' "$FAKE_PREVIOUS_DIGEST"
  else
    exit 1
  fi
elif [ "$1" = "pull" ] || [ "$1" = "tag" ]; then
  :
elif [ "$1" = "push" ]; then
  : >"$FAKE_DOCKER_STATE"
elif [ "$1 ${2:-}" = "image rm" ]; then
  :
else
  echo "unexpected fake docker invocation: $*" >&2
  exit 2
fi
SH
chmod +x "$tmpdir/bin/docker"
fixture_commit="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
fixture_source_digest="sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
fixture_previous_digest="sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
promotion_env=(
  PATH="$tmpdir/bin:$PATH"
  IMAGE=myoxus
  TAG_PREFIX=registry.example.invalid/myoxus
  RELEASE_REF=1.2.3
  GITHUB_SHA="$fixture_commit"
  FAKE_COMMIT="$fixture_commit"
  FAKE_SOURCE_DIGEST="$fixture_source_digest"
  FAKE_DOCKER_STATE="$tmpdir/promotion-state"
)
expect_failure semantic-tag-collision \
  env "${promotion_env[@]}" FAKE_PREVIOUS_DIGEST="$fixture_previous_digest" \
  bash build/scripts/ci/promote-container-image.sh
grep -q 'Refusing to replace semantic tag' "$tmpdir/semantic-tag-collision.log"
test ! -e "$tmpdir/promotion-state"
expect_failure semantic-tag-wrong-repair-proof \
  env "${promotion_env[@]}" \
  FAKE_PREVIOUS_DIGEST="$fixture_previous_digest" \
  ALLOW_RELEASE_TAG_REPAIR=1.2.3 \
  REPAIR_EXPECTED_PREVIOUS_DIGEST="$fixture_source_digest" \
  bash build/scripts/ci/promote-container-image.sh
grep -q 'Refusing to replace semantic tag' "$tmpdir/semantic-tag-wrong-repair-proof.log"
test ! -e "$tmpdir/promotion-state"
env "${promotion_env[@]}" \
  FAKE_PREVIOUS_DIGEST="$fixture_previous_digest" \
  ALLOW_RELEASE_TAG_REPAIR=1.2.3 \
  REPAIR_EXPECTED_PREVIOUS_DIGEST="$fixture_previous_digest" \
  bash build/scripts/ci/promote-container-image.sh >/dev/null
test -e "$tmpdir/promotion-state"

section "desktop release ownership"
grep -q 'docker push "$commit_image"' build/scripts/ci/build-container-image.sh
! grep -q 'docker push "$release_image"' build/scripts/ci/build-container-image.sh
! grep -q 'verify-server-source-provenance' build/scripts/ci/build-container-image.sh
! grep -q 'verify-server-source-provenance' build/scripts/release/release-containers.sh
! grep -q 'build/scripts/test/run.sh' build/scripts/release/release-containers.sh
grep -q 'release-containers.sh' build/scripts/release/release.sh
grep -q 'release-clients.sh' build/scripts/release/release.sh
grep -q 'MYOXUS_FORGEJO_TOKEN' build/scripts/release/forgejo-client-release.mjs
grep -q 'release-desktop.yml' build/scripts/release/forgejo-client-release.mjs
test -f build/scripts/ci/publish-distribution-overview.mjs
grep -q 'publish-distribution-overview.mjs' \
  .forgejo/workflows/release-linux.yml \
  build/scripts/ci/publish-electron-release.mjs
grep -q 'const PLATFORMS = \["linux", "windows", "macos"\]' \
  build/scripts/release/forgejo-client-release.mjs
node --input-type=module -e 'import { planClientRuns, platformsForScope } from "./build/scripts/release/forgejo-client-release.mjs"; import assert from "node:assert/strict"; assert.deepEqual(planClientRuns(platformsForScope(), []), [{scope:"clients"}]);'
! grep -q 'release)' build/scripts/release/release.sh
! grep -Eq 'yarn (install|build)|docker (build|compose)|cargo (build|test|check)' \
  build/scripts/release/release.sh \
  build/scripts/release/release-clients.sh \
  build/scripts/release/forgejo-client-release.mjs \
  build/scripts/release/release-containers.sh
grep -q 'Accept and promote container images' .forgejo/workflows/release-linux.yml
! grep -Eq 'docker (build|buildx build)' \
  build/scripts/ci/accept-and-promote-container-images.sh \
  build/scripts/ci/promote-container-image.sh
! grep -q 'build_linux_packages' .forgejo/workflows/release-linux.yml
! grep -q 'release\.linux\.packages' .forgejo/workflows/release-linux.yml
! grep -q 'yarn install' .forgejo/workflows/release-linux.yml
! grep -q 'electron\.desktop-sbom' .forgejo/workflows/release-desktop.yml
grep -q 'Linux x64 package set on Debian CI' \
  .forgejo/workflows/release-desktop.yml
grep -q '"native:ensure"' client/apps/electron/scripts/stage-package.ts
grep -q 'unset GH_TOKEN GITHUB_TOKEN GITLAB_TOKEN' \
  build/scripts/ci/run-release-linux-packages.sh
grep -q 'reconcile-registry' .forgejo/workflows/release-linux.yml
grep -q 'reconcile-registry-\*)' build/scripts/ci/accept-and-promote-container-images.sh
grep -q 'github_sha="${GITHUB_REF_NAME#reconcile-registry-}"' \
  build/scripts/ci/accept-and-promote-container-images.sh

node - <<'NODE'
const { readFileSync } = require("node:fs");
const { parse } = require("yaml");
const { loadTestMatrix } = require("./build/scripts/test/matrix-loader.mjs");

const { suites, pathRules } = loadTestMatrix(process.cwd());
const electronBaseline = suites.find(
  suite => suite.id === "electron.build.baseline",
);
const manifestGuardInvocations =
  electronBaseline?.command.match(
    /verify-electron-manifest-ownership\.mjs/g,
  ) ?? [];
if (manifestGuardInvocations.length !== 1) {
  throw new Error(
    `electron.build.baseline must invoke the manifest ownership guard exactly once; got ${manifestGuardInvocations.length}`,
  );
}
const dependencyHealth = suites.find(
  suite => suite.id === "dependency.health",
);
if (
  dependencyHealth?.blocking_mode !== "blocking" ||
  dependencyHealth.command !==
    "bash build/scripts/ci/run-dependency-health-report.sh" ||
  !dependencyHealth.changed_path_selectors.includes(".yarnrc.yml")
) {
  throw new Error(
    "dependency.health must propagate hard release-closure policies while the wrapper absorbs unrelated report-only repository debt",
  );
}
const dependencyHealthRunner = readFileSync(
  "build/scripts/ci/run-dependency-health-report.sh",
  "utf8",
);
if (
  !dependencyHealthRunner.includes("AUDIT_MIN_SEVERITY=moderate") ||
  !dependencyHealthRunner.includes(
    'run_policy_step "General release dependency policy"',
  ) ||
  !dependencyHealthRunner.includes(
    'run_policy_step "Electron dependency policy"',
  )
) {
  throw new Error(
    "dependency health must retain Moderate+ Yarn findings while release-closure policies remain blocking",
  );
}
const dependencyWorkflowSource = readFileSync(
  ".forgejo/workflows/dependency-health.yml",
  "utf8",
);
const dependencyWorkflow = parse(dependencyWorkflowSource);
const dependencyTriggers = Object.keys(dependencyWorkflow.on).sort().join();
if (dependencyTriggers !== "schedule,workflow_dispatch") {
  throw new Error(
    "Dependency health must run only on the nightly schedule and explicit manual dispatch, never on push/PR events",
  );
}
if (
  !Array.isArray(dependencyWorkflow.on.schedule) ||
  dependencyWorkflow.on.schedule.length !== 1 ||
  dependencyWorkflow.on.schedule[0]?.cron !== "17 4 * * *"
) {
  throw new Error(
    "Dependency health must keep a single nightly cron slot at 04:17 UTC after vuln-db and Renovate",
  );
}
if (
  !String(dependencyWorkflow.jobs["dependency-health"]?.if ?? "").includes(
    "vars.MYOXUS_AUTOMATION_ENABLED == 'true'",
  )
) {
  throw new Error(
    "Scheduled dependency-health runs must be gated by MYOXUS_AUTOMATION_ENABLED",
  );
}
const dependencyRule = pathRules.find(
  rule => rule.id === "electron-desktop-sbom",
);
if (
  !dependencyRule?.paths.includes(".yarnrc.yml") ||
  !dependencyRule?.select_suites.includes("electron.build.baseline") ||
  !dependencyRule.select_suites.includes("electron.desktop-sbom")
) {
  throw new Error(
    "root manifest and lockfile changes must select both Electron baseline and desktop SBOM contracts",
  );
}

const releaseLinuxSource = readFileSync(
  ".forgejo/workflows/release-linux.yml",
  "utf8",
);
const workflow = parse(releaseLinuxSource);
const expectedReleaseJobs = [
  "container-preflight",
  "public-source",
  "server-compile",
  "server-image",
  "web-frontend-image",
  "admin-frontend-image",
  "container-acceptance",
  "native-packages",
  "native-install-deb",
  "native-install-rpm",
  "native-release",
];
const actualReleaseJobs = Object.keys(workflow.jobs).sort();
const jobNeedsList = (job) => {
  const needs = workflow.jobs[job]?.needs;
  return Array.isArray(needs) ? needs : needs ? [needs] : [];
};
for (const job of ["public-source", "server-compile", "server-image", "web-frontend-image", "admin-frontend-image"]) {
  if (!jobNeedsList(job).includes("container-preflight")) {
    throw new Error(`${job} must wait for the early dependency security gate`);
  }
}
const earlySecurity = workflow.jobs["container-preflight"].steps.find(
  step => String(step.run).includes("scan-server-dependencies.sh server/Cargo.lock"),
);
if (!earlySecurity || earlySecurity["continue-on-error"] || !String(earlySecurity.if ?? "").includes("inputs.build_server")) {
  throw new Error("Server preflight must block on vulnerable locked dependencies");
}
const preflightSteps = workflow.jobs["container-preflight"].steps;
const runtimePrecheck = preflightSteps.find(
  step => String(step.run).includes("ensure-server-runtime-base.sh"),
);
if (!runtimePrecheck || runtimePrecheck["continue-on-error"]) {
  throw new Error("Server preflight must ensure a fresh Grype-verified server runtime base before builds");
}
const vulnRefreshSource = readFileSync(".forgejo/workflows/refresh-vulnerability-database.yml", "utf8");
if (!vulnRefreshSource.includes("ensure-server-runtime-base.sh") || !vulnRefreshSource.includes("scan-server-dependencies.sh")) {
  throw new Error("Nightly vulnerability refresh must also refresh and Grype-scan the hardened server runtime base");
}
const releasePolicy = preflightSteps.find(
  step => String(step.run).includes(
    "node build/scripts/ci/generate-security-policy.mjs --check",
  ),
);
if (!releasePolicy || releasePolicy["continue-on-error"] || releasePolicy.if ||
    preflightSteps.indexOf(releasePolicy) > preflightSteps.indexOf(earlySecurity)) {
  throw new Error("Release policy drift must block before the security scan and container builds");
}
if (
  actualReleaseJobs.length !== expectedReleaseJobs.length ||
  actualReleaseJobs.some((job, index) => job !== expectedReleaseJobs.toSorted()[index])
) {
  throw new Error(
    `release-linux.yml has unexpected job topology; got ${actualReleaseJobs.join(", ")}`,
  );
}
if (
  !jobNeedsList("server-image").includes("server-compile") ||
  !jobNeedsList("native-packages").includes("server-compile") ||
  !String(workflow.jobs["server-image"].steps.map(s => s.run ?? "").join("\n")).includes("resolve-server-binaries.sh") ||
  !String(workflow.jobs["native-packages"].steps.map(s => s.run ?? "").join("\n")).includes("SERVER_PREBUILT_BIN_DIR")
) {
  throw new Error("server-image and native-packages must both reuse compiled binaries from server-compile without recompiling");
}
const serverBuildWorkflow = parse(
  readFileSync(".forgejo/workflows/server-build.yml", "utf8"),
);
if (serverBuildWorkflow.on?.push) {
  throw new Error("server-build.yml must not trigger automatically on push/tags");
}
// Frontend SBOM tooling needs the locked dependencies, but release-linux.yml must
// never orchestrate desktop/Electron builds or run root postinstall.
const installs = releaseLinuxSource.match(/^[ \t]*yarn install[^\n]*/gm) ?? [];
const withoutInstallRunners = releaseLinuxSource.replaceAll(/electron-(?:ubuntu|fedora)-[^\s,\]]+/g, "");
if (/electron|desktop/i.test(withoutInstallRunners) ||
    installs.some((line) => line.trim() !== "yarn install --immutable --mode=skip-build")) {
  throw new Error("release-linux.yml must not orchestrate desktop builds");
}
for (const job of ["container-preflight", "server-image", "web-frontend-image", "admin-frontend-image"]) {
  if (String(workflow.jobs[job].if).includes("reconcile-registry")) {
    throw new Error(`${job} must not run for registry-only reconciliation`);
  }
}
if (!String(workflow.jobs["container-acceptance"].if).includes("reconcile-registry")) {
  throw new Error("container acceptance does not own registry-only reconciliation");
}
const serverSteps = workflow.jobs["server-image"].steps;
const recoveryStep = serverSteps.find(
  step => step.name === "Resolve server source revision",
);
if (!recoveryStep || !String(recoveryStep.run).includes("git checkout --detach")) {
  throw new Error("server release recovery does not materialize the original source commit");
}
// Run the actual source-selection step: recovery retains its old source, while
// an explicit same-version correction must compile the selected current source.
const sourceSelectionFixture = require("node:fs").mkdtempSync(`${require("node:os").tmpdir()}/myoxus-source-selection-`);
try {
  const fs = require("node:fs");
  fs.writeFileSync(`${sourceSelectionFixture}/git`, '#!/bin/sh\nif [ "$1" = rev-list ]; then printf "%s\\n" aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; fi\n', { mode: 0o755 });
  for (const repair of ["", "0.41.38"]) {
    const envFile = `${sourceSelectionFixture}/environment`;
    fs.writeFileSync(envFile, "");
    const result = require("node:child_process").spawnSync("bash", ["-c", String(recoveryStep.run).replaceAll("${{ github.event_name }}", "workflow_dispatch")], {
      env: { ...process.env, PATH: `${sourceSelectionFixture}:${process.env.PATH}`, GITHUB_SHA: "b".repeat(40), GITHUB_ENV: envFile, RUNNER_TEMP: sourceSelectionFixture, SERVER_VERSION_INPUT: "0.41.38", PUBLISH_CONTAINERS_REQUESTED: "true", BUILD_FRONTENDS_REQUESTED: "false", REPAIR_RELEASE_VERSION_INPUT: repair, RELEASE_TARGET_INPUT: "containers" },
      encoding: "utf8", timeout: 10000,
    });
    if (result.status !== 0 || !fs.readFileSync(envFile, "utf8").includes(`RELEASE_SOURCE_SHA=${(repair ? "b" : "a").repeat(40)}`)) {
      throw new Error(`Wrong source selected for repair=${repair}: ${result.stderr}`);
    }
  }
} finally {
  require("node:fs").rmSync(sourceSelectionFixture, { recursive: true, force: true });
}
const serverEvidenceStep = serverSteps.find(
  step => step.name === "Verify server provenance evidence",
);
const serverStageStep = serverSteps.find(
  step => step.name === "Stage server provenance evidence",
);
if (
  !String(serverEvidenceStep?.run).includes(
    "verify-container-build-evidence.mjs",
  ) ||
  !String(serverEvidenceStep?.run).includes("dist/container-build/server") ||
  !String(serverStageStep?.run).includes("server-container-provenance")
) {
  throw new Error(
    "Server OCI evidence is not verified and staged from its role directory",
  );
}
for (const [jobName, artifactKind] of [
  ["web-frontend-image", "web-frontend-container-provenance"],
  ["admin-frontend-image", "admin-frontend-container-provenance"],
]) {
  const frontendSteps = workflow.jobs[jobName].steps;
  const frontendEvidenceSteps = frontendSteps.filter(
    step => step.name === "Verify frontend provenance evidence",
  );
  const frontendStageSteps = frontendSteps.filter(
    step => step.name === "Stage frontend provenance evidence",
  );
  if (frontendEvidenceSteps.length !== 1 || frontendStageSteps.length !== 1) {
    throw new Error(`${jobName} must verify and stage evidence exactly once`);
  }
  const frontendEvidenceRun = String(frontendEvidenceSteps[0].run);
  const frontendStageRun = String(frontendStageSteps[0].run);
  for (const requiredAnchor of [
    "dist/container-build/$ARTIFACT",
    "verify-container-build-evidence.mjs",
    "verify-artifact-manifest.sh",
    "verify-sha256sums.sh",
  ]) {
    if (!frontendEvidenceRun.includes(requiredAnchor)) {
      throw new Error(`${jobName} evidence step is missing ${requiredAnchor}`);
    }
  }
  for (const requiredAnchor of [
    "dist/container-build/$ARTIFACT",
    artifactKind,
  ]) {
    if (!frontendStageRun.includes(requiredAnchor)) {
      throw new Error(`${jobName} staging step is missing ${requiredAnchor}`);
    }
  }
}
for (const artifactKind of [
  "server-container-provenance",
  "web-frontend-container-provenance",
  "admin-frontend-container-provenance",
]) {
  const occurrences =
    releaseLinuxSource.match(new RegExp(artifactKind, "g"))?.length ?? 0;
  if (occurrences !== 1) {
    throw new Error(
      `release-linux.yml must stage ${artifactKind} exactly once; got ${occurrences}`,
    );
  }
}
const desktopWorkflow = parse(
  readFileSync(".forgejo/workflows/release-desktop.yml", "utf8"),
);
for (const [name, job] of Object.entries(desktopWorkflow.jobs)) {
  const publish = job.steps.findIndex(step => step.run?.includes("node build/scripts/ci/publish-electron-release.mjs"));
  if (publish < 0) continue;
  const stage = job.steps.findIndex(step => step.run?.includes("stage-runner-artifacts.sh"));
  if (stage < 0 || stage >= publish) throw new Error(`${name} must stage original bytes before publication`);
}
const desktopPreflightRuns = desktopWorkflow.jobs["contract-preflight"].steps
  .map(step => String(step.run ?? ""))
  .join("\n");
const dependencyPolicyInvocations =
  desktopPreflightRuns.match(/verify-electron-dependency-policy\.mjs/g) ?? [];
if (dependencyPolicyInvocations.length !== 1) {
  throw new Error(
    `Desktop preflight must invoke the Electron dependency policy exactly once; got ${dependencyPolicyInvocations.length}`,
  );
}
const linuxJob = desktopWorkflow.jobs["linux-packages"];
if (!linuxJob) {
  throw new Error("release-desktop.yml must own the Linux package build");
}
if (
  JSON.stringify(linuxJob["runs-on"]) !==
    JSON.stringify(["self-hosted", "linux", "x64", "ci-build"])
) {
  throw new Error("Linux packages must run on the generic Debian ci-build runner");
}
const linuxRuns = linuxJob.steps
  .map(step => String(step.run ?? ""))
  .join("\n");
const linuxBuildStep = linuxJob.steps.find(
  step => step.name === "Build the complete Linux package set once",
);
if (
  !linuxRuns.includes("--suite release.linux.packages --strict") ||
  linuxBuildStep?.env?.LINUX_TARGETS !== "deb,rpm,flatpak"
) {
  throw new Error("Debian Linux build does not invoke the complete package suite");
}
if (linuxRuns.includes("yarn install")) {
  throw new Error("Desktop Linux job must not install before its owning wrapper");
}
const linuxWrapperSource = readFileSync(
  "build/scripts/ci/run-release-linux-packages.sh",
  "utf8",
);
const linuxInstallIndex = linuxWrapperSource.indexOf("yarn install --immutable");
const linuxPlaywrightIndex = linuxWrapperSource.indexOf(
  "yarn playwright install chromium",
);
const linuxPreinstallIndex = linuxWrapperSource.indexOf("yarn run preinstall");
if (
  linuxInstallIndex === -1 ||
  linuxPlaywrightIndex === -1 ||
  linuxPreinstallIndex === -1 ||
  linuxInstallIndex > linuxPlaywrightIndex ||
  linuxPlaywrightIndex > linuxPreinstallIndex
) {
  throw new Error(
    "The Linux package owner must materialize Yarn state and pinned Chromium before invoking package scripts",
  );
}
const scopeInput = desktopWorkflow.on?.workflow_dispatch?.inputs?.scope;
if (
  scopeInput?.default !== "clients" ||
  JSON.stringify(scopeInput.options) !==
    JSON.stringify(["full", "clients", "linux", "windows", "macos"])
) {
  throw new Error(
    "Desktop releases must default to clients and retain the exact five scopes",
  );
}
for (const job of [
  "macos-unsigned-test",
  "macos-update-e2e",
  "macos-packages",
  "windows-unsigned-test",
  "windows-update-e2e",
  "aggregate-release",
]) {
  if (!String(desktopWorkflow.jobs[job]?.if).includes("inputs.scope == 'full'")) {
    throw new Error(`${job} must remain exclusive to the full signed release`);
  }
}
const windowsJob = desktopWorkflow.jobs["windows-packages"];
const windowsCondition = String(windowsJob?.if);
const windowsPowerShellShell =
  "powershell -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command \"& ([ScriptBlock]::Create([IO.File]::ReadAllText('{0}')))\"";
const windowsToolchain =
  ". ./build/scripts/ci/verify-windows-electron-toolchain.ps1";
if (
  !windowsCondition.includes("inputs.scope == 'full'") ||
  !windowsCondition.includes("inputs.scope == 'clients'") ||
  !windowsCondition.includes("inputs.scope == 'windows'") ||
  JSON.stringify(windowsJob?.["runs-on"]) !==
    JSON.stringify(["self-hosted", "windows", "x64", "ci-build"])
) {
  throw new Error("The Windows owner must serve full and platform client releases on ci-build");
}
if (
  windowsJob.steps.some(
    step =>
      String(step.shell ?? "") === "pwsh" ||
      (String(step.shell ?? "").startsWith("powershell") &&
        String(step.shell) !== windowsPowerShellShell),
  )
) {
  throw new Error(
    "Windows release steps must use the installed Windows PowerShell with process-scoped execution-policy bypass",
  );
}
const windowsStep = name =>
  windowsJob.steps.find(candidate => candidate.name === name);
const cellStage = windowsStep("Stage digest-bound Windows cell")?.run ?? "";
if (!cellStage.includes('formats = @("nsis", "zip")') ||
    !cellStage.includes('[Text.UTF8Encoding]::new($false)') ||
    !cellStage.includes('[IO.File]::WriteAllText("$temporary/cell.json"')) {
  throw new Error("Linux aggregation needs Windows NSIS/ZIP cell metadata in BOM-free UTF-8");
}
for (const mode of ["signed", "unsigned-test"]) {
  const job = mode === "signed" ? windowsJob : desktopWorkflow.jobs["windows-unsigned-test"];
  if (!job.steps.some(step => step.run?.includes("verify-windows-client-install.ps1") &&
      step.run.includes("-Runtime " + mode))) {
    throw new Error("All Windows runtime gates must use the installation owner");
  }
}
for (const signedStep of [
  "Import the workflow-scoped signing certificate",
  "Build and Authenticode-sign NSIS, ZIP, and contained executables",
]) {
  if (String(windowsStep(signedStep)?.if) !== "${{ inputs.scope == 'full' }}") {
    throw new Error(`${signedStep} must remain exclusive to the full signed release`);
  }
}
if (
  String(windowsStep("Build Windows NSIS and ZIP once")?.if) !==
  "${{ inputs.scope == 'clients' || inputs.scope == 'windows' }}"
) {
  throw new Error("Normal Windows publication must reuse the existing unsigned package path");
}
for (const removed of [
  "aggregate-linux-release",
  "publish-linux-release",
  "aggregate-windows-release",
  "publish-windows-release",
]) {
  if (desktopWorkflow.jobs[removed]) {
    throw new Error(`${removed} must not reintroduce a candidate/publication handoff`);
  }
}
const windowsRuns = windowsJob.steps
  .map(step => String(step.run ?? ""))
  .join("\n");
if (
  !windowsRuns.includes(windowsToolchain) ||
  !windowsRuns.includes("yarn playwright install chromium") ||
  !windowsRuns.includes("--scope windows") ||
  !windowsRuns.includes("--require-publishable") ||
  !windowsRuns.includes("publish-electron-release.mjs") ||
  !windowsRuns.includes("verify-windows-client-install.ps1")
) {
  throw new Error("Windows client release lacks its single build, install, metadata, or publisher path");
}
const packagingWorkflow = parse(readFileSync(
  ".forgejo/workflows/electron-packaging.yml",
  "utf8",
));
if (packagingWorkflow.on.workflow_dispatch.inputs.verify_updates.default !== false) {
  throw new Error("Ordinary packaging must not implicitly run N/N+1 updates");
}
// Forgejo's server-side job planner receives dispatch booleans as strings;
// the runner can expose typed booleans. Both must select exactly one journey.
for (const verifyUpdates of [false, "false", true, "true"]) {
  const updates = verifyUpdates === true || verifyUpdates === "true";
  for (const platform of ["linux", "macos", "windows"]) {
    const inputs = {
      verify_updates: verifyUpdates,
      platform,
      update_artifact_run: "",
      linux_update_backends: "all",
    };
    const needs = {
      "source-contract": { result: "success" },
      "linux-update-fixtures": { result: "success" },
    };
    const selected = (job) => {
      const expression = String(packagingWorkflow.jobs[job].if)
        .replace(/^\$\{\{\s*|\s*\}\}$/g, "")
        .replace(/\bneeds\.([\w-]+)/g, "needs['$1']");
      return Boolean(Function("inputs", "needs", "cancelled", `return (${expression});`)(inputs, needs, () => false));
    };
    for (const owner of ["linux", "macos", "windows"]) {
      if (selected(`${owner}-package`) !== (!updates && owner === platform)) {
        throw new Error(`Packaging routing failed for ${platform}, verify_updates=${JSON.stringify(verifyUpdates)}, owner=${owner}`);
      }
    }
    if (selected(`${platform}-update-e2e`) !== updates) {
      throw new Error(`Update routing failed for ${platform}, verify_updates=${JSON.stringify(verifyUpdates)}`);
    }
  }
}
const {uploadOwner} = require("./build/scripts/ci/queue-electron-upload.mjs");
const uploadJob = (id, status, seconds=0) => ({id, status:"running", steps:[
  {name:"Queue Electron upload", status, started:new Date(1000*seconds).toISOString()},
]});
if (uploadOwner([uploadJob(3,"running"), uploadJob(1,"waiting"), uploadJob(2,"running")]) !== 2 ||
    uploadOwner([uploadJob(2,"running",2), uploadJob(3,"running")]) !== 3 ||
    uploadOwner([uploadJob(2,"running"), uploadJob(3,"success")]) !== 3 ||
    uploadOwner([uploadJob(2,"failure"), uploadJob(3,"running")]) !== 3) {
  throw new Error("Ready uploads must queue by time and job ID behind any admitted transfer");
}
for (const workflow of [desktopWorkflow, packagingWorkflow]) {
  for (const [key, job] of Object.entries(workflow.jobs)) {
    if (["source-contract","linux-packages"].includes(key)) continue; // Required predecessor, no parallel uploads
    const index = job.steps.findIndex(step => String(step.uses).includes("upload-artifact@"));
    if (index < 0) continue;
    const queue = job.steps[index - 1];
    if (queue?.env?.UPLOAD_JOB !== job.name || queue.name !== "Queue Electron upload" ||
        queue.run !== "node build/scripts/ci/queue-electron-upload.mjs" ||
        job.steps.some(step => String(step.uses).includes("upload-artifact@") &&
          step.if && !step.if.includes("steps.upload_queue.outcome == 'success'"))) {
      throw new Error("Concurrent Electron uploads must wait at the transfer boundary: " + key);
    }
  }
  const linux = workflow.jobs["linux-update-e2e"];
  const windows = workflow.jobs["windows-update-e2e"];
  const nativeRunner = "${{ matrix.backend == 'deb' && 'electron-ubuntu-24.04-x64' || matrix.backend == 'rpm' && 'electron-fedora-44-x64' || 'ci-build' }}";
  if (linux["runs-on"].at(-1) !== nativeRunner) {
    throw new Error("Native update backends must use their owning installation OS");
  }
  const install = linux.steps.find(step => /Install (?:JavaScript )?dependencies/.test(step.name ?? ""));
  const receive = linux.steps.find(step => step.name === "Receive exact native N/N+1 and Playwright runtime");
  const fixture = workflow.jobs["linux-update-fixtures"];
  if (install?.if !== "${{ matrix.backend == 'flatpak' }}" ||
      !String(receive?.if).includes("matrix.backend != 'flatpak'") ||
      !fixture?.["runs-on"].includes("ci-build") ||
      !fixture.steps.some(step => String(step.run ?? "").includes("-- --build-only")) ||
      !linux.needs.includes("linux-update-fixtures")) {
    throw new Error("Native install owners must consume the shared built fixtures without installing the workspace");
  }
  const windowsUpdate = windows.steps.find(step => step.env?.MYOXUS_UPDATE_E2E_BACKEND);
  if (windowsUpdate?.shell !== windowsPowerShellShell ||
      windowsUpdate.run !== "./build/scripts/ci/run-windows-electron-update.ps1" ||
      windowsUpdate.env.CARGO_BUILD_JOBS !== "2") {
    throw new Error("Windows N/N+1 needs the shared PowerShell owner and bounded native builds");
  }
  const windowsChannels = workflow === packagingWorkflow
    ? "${{ (!inputs.update_channel || inputs.update_channel == 'all') && fromJSON('[\"stable\",\"beta\",\"internal\"]') || fromJSON(format('[\"{0}\"]', inputs.update_channel)) }}"
    : ["stable","beta","internal"];
  const windowsBackends = workflow === packagingWorkflow
    ? "${{ inputs.windows_update_backend == 'nsis' && fromJSON('[\"nsis\"]') || inputs.windows_update_backend == 'zip' && fromJSON('[\"zip\"]') || fromJSON('[\"nsis\",\"zip\"]') }}"
    : ["nsis","zip"];
  if (JSON.stringify(windows.strategy.matrix.channel) !== JSON.stringify(windowsChannels) || JSON.stringify(windows.strategy.matrix.backend) !== JSON.stringify(windowsBackends)) {
    throw new Error("Windows update coverage must retain both formats across every channel");
  }
  const mac = workflow.jobs["macos-update-e2e"];
  const update = mac.steps.find(step=>step.env?.MYOXUS_UPDATE_E2E_BACKEND);
  if (update?.env.MYOXUS_UPDATE_E2E_BACKEND !== "homebrew" || Object.keys(update.env).some(key=>key.startsWith("APPLE_"))) {
    throw new Error("Regular macOS upgrade verification is external and must not require Apple credentials");
  }
}
if (packagingWorkflow.on.workflow_dispatch.inputs.windows_update_backend.default !== "all" || packagingWorkflow.on.workflow_dispatch.inputs.update_channel.default !== "all") {
  throw new Error("Windows update retries must retain both backends and all channels by default");
}
const macLabels = ["self-hosted", "macos", "x64", "electron-macos-x64"];
if (packagingWorkflow.concurrency?.["cancel-in-progress"] !== false ||
    packagingWorkflow.concurrency?.group !== "${{ github.workflow }}-${{ github.ref }}-${{ (inputs.verify_updates == true || inputs.verify_updates == 'true') && 'updates' || 'packages' }}") {
  throw new Error("Queue packages and N/N+1 independently per branch without canceling native builds");
}
for (const filename of [".forgejo/workflows/electron-packaging.yml", ".forgejo/workflows/release-desktop.yml", ".forgejo/workflows/graphql-codegen.yml", "build/scripts/ci/verify-macos-electron-toolchain.sh"]) {
  const source = readFileSync(filename, "utf8");
  if (/electron-macos-\d|sw_vers[^\n]*(?:=|test|grep)/.test(source)) {
    throw new Error(`${filename} must not impose an exact macOS release`);
  }
}
for (const [name, job] of Object.entries(desktopWorkflow.jobs).filter(([name]) => name.startsWith("macos-"))) {
  if (JSON.stringify(job["runs-on"]) !== JSON.stringify(macLabels)) {
    throw new Error(`${name} must run on the actual x64 macOS host`);
  }
  if (name !== "macos-packages" && JSON.stringify(job.strategy?.matrix ?? {}).includes("arm64")) {
    throw new Error(`${name} must not claim native ARM64 execution on x64`);
  }
}
const macPackage = packagingWorkflow.jobs["macos-package"];
for (const job of [macPackage, desktopWorkflow.jobs["macos-packages"], desktopWorkflow.jobs["macos-unsigned-test"]].filter(Boolean)) {
  if (!job.steps.some(step => String(step.run ?? "").includes("verify-macos-packaging-artifacts.sh") ||
    (step.run?.includes("run-macos-electron-product-flow.sh") &&
     readFileSync("build/scripts/ci/run-macos-electron-product-flow.sh", "utf8").includes("verify-macos-packaging-artifacts.sh")))) {
    throw new Error("macOS packaging must validate the relocated ZIP and DMG, not only the source application");
  }
}
if (JSON.stringify(macPackage["runs-on"]) !== JSON.stringify(macLabels) ||
    JSON.stringify(macPackage.strategy.matrix.arch) !== JSON.stringify(["x64", "arm64"])) {
  throw new Error("macOS packaging must build both targets on x64");
}
const signedMac = desktopWorkflow.jobs["macos-packages"];
const nativeMacTest = macPackage.steps.find(step => step.name === "Run native x64 Electron tests");
if (nativeMacTest?.if !== "${{ matrix.arch == 'x64' }}" ||
    nativeMacTest.env?.CARGO_BUILD_TARGET !== "x86_64-apple-darwin" ||
    nativeMacTest.run !== "build/scripts/test/run.sh --suite electron.vitest --strict") {
  throw new Error("macOS native Electron tests must use the matrix suite only on x64");
}
const nativeStep = signedMac.steps.find(step => step.name === "Install DMG and ZIP independently and run the signed runtime gate");
const crossStep = signedMac.steps.find(step => String(step.run ?? "").includes("macos-build-only-evidence.mjs"));
if (nativeStep.if !== "${{ matrix.arch == 'x64' }}" || crossStep.if !== "${{ matrix.arch == 'arm64' }}") {
  throw new Error("Runtime and ARM64 build-only evidence must have distinct architecture gates");
}
if (
  JSON.stringify(packagingWorkflow.jobs?.["windows-package"]?.["runs-on"]) !==
    JSON.stringify(["self-hosted", "windows", "x64", "ci-build"])
) {
  throw new Error("The existing Windows packaging CI must use the registered ci-build runner");
}
if (
  packagingWorkflow.jobs?.["windows-package"]?.steps?.some(
    step =>
      String(step.shell ?? "") === "pwsh" ||
      (String(step.shell ?? "").startsWith("powershell") &&
        String(step.shell) !== windowsPowerShellShell),
  )
) {
  throw new Error(
    "The existing Windows packaging CI must use the runner-compatible Windows PowerShell invocation",
  );
}
const packagingWindowsRuns = packagingWorkflow.jobs["windows-package"].steps
  .map(step => String(step.run ?? ""))
  .join("\n");
if (
  !packagingWindowsRuns.includes(windowsToolchain) ||
  !packagingWindowsRuns.includes("yarn playwright install chromium")
) {
  throw new Error(
    "The existing Windows packaging CI must materialize native and browser build inputs",
  );
}
const windowsToolchainSource = readFileSync(
  "build/scripts/ci/verify-windows-electron-toolchain.ps1",
  "utf8",
);
for (const required of [
  'Join-Path $temporaryRoot "node-runtime"',
  'Join-Path $env:USERPROFILE ".cargo"',
  "rustup/archive/$rustupVersion/x86_64-pc-windows-msvc/rustup-init.exe",
  "86478e53f769379d7f0ebfa7c9aa97cb76ca92233f79aa2cc0dbee2efaac73c7",
  "--no-modify-path --profile minimal --default-toolchain none",
  "rustup toolchain install stable --profile minimal",
  "--manifest-path client/libs/local-store/Cargo.toml",
]) {
  if (!windowsToolchainSource.includes(required)) {
    throw new Error(`Windows Electron toolchain contract is missing: ${required}`);
  }
}
if (windowsToolchainSource.includes('Join-Path $temporaryRoot "node"')) {
  throw new Error(
    "Windows Electron toolchain must not extract Node into $nodeTools/node (breaks Git Bash npm shims with exit 126)",
  );
}
const linuxInstall = desktopWorkflow.jobs["linux-install"];
const linuxPublish = desktopWorkflow.jobs["linux-publish"];
const linuxPublishRuns = linuxPublish?.steps.map(step => String(step.run ?? "")).join("\n") ?? "";
const installRuns = linuxInstall?.steps.map(step => String(step.run ?? "")).join("\n") ?? "";
const evidenceAssert = require("node:assert/strict");
const {
  requireRuntimeEvent, validateOfflineRoute, validateServerInfo, validatePackageName,
} = require("./build/scripts/ci/verify-electron-product-flow-evidence.mjs");
const pinnedServer = readFileSync("server/Cargo.toml", "utf8")
  .split("[workspace.package]", 2)[1].match(/^\s*version\s*=\s*"([^"]+)"/m)[1];
const info = { flavor: "myoxus-rust", initialized: true, version: pinnedServer };
validateServerInfo(info, "production contract");
evidenceAssert.throws(() => validateServerInfo({...info, version:pinnedServer + "-wrong"}, "drift"), /initialized Myoxus server/);
validateOfflineRoute("assets://./workspace/ws/doc", "ws", "doc");
for (const url of ["https://example.org/workspace/ws/doc", "assets://other/workspace/ws/doc", "assets://./workspace/ws/doc2"]) {
  evidenceAssert.throws(() => validateOfflineRoute(url, "ws", "doc"), /offline route/);
}
const event = {level:"error", source:"requestfailed", text:"net::ERR_INTERNET_DISCONNECTED", url:"assets://./_server/test/graphql", method:"POST", operationType:"query"};
requireRuntimeEvent(event, "CDP request");
evidenceAssert.throws(() => requireRuntimeEvent({...event, operationType:"unknown"}, "CDP request"), /invalid operation/);
evidenceAssert.throws(() => requireRuntimeEvent({...event, body:"unexpected"}, "CDP request"), /exactly/);
const windowsCell = {platform:"windows", arch:"x64", channel:"stable"};
validatePackageName("myoxus-1.2.3-stable-windows-x64.exe", windowsCell, "1.2.3", "nsis");
evidenceAssert.throws(() => validatePackageName("myoxus-1.2.3-stable-windows-x64.zip", windowsCell, "1.2.3", "nsis"), /release tuple/);
const aggregateSteps = desktopWorkflow.jobs["aggregate-release"].steps;
const evidenceCommand = aggregateSteps.find(step => step.run?.includes("verify-electron-product-flow-evidence.mjs")).run;
const evidenceInputs = evidenceCommand.split("verify-electron-product-flow-evidence.mjs")[1].match(/[^\s"]+\/(?:product-flow|build-only)\.json/g);
if (new Set(evidenceInputs).size !== 9 ||
    !linuxInstall.steps.some(step => step.run?.includes("run-linux-electron-product-flow.sh") &&
      step.if === "${{ inputs.scope == 'full' }}")) {
  throw new Error("Full desktop verification requires nine distinct inputs and installed Linux product flows");
}
for (const format of ["deb","rpm","flatpak"]) {
  const receive = aggregateSteps.find(step => step.with?.name === "linux-install-" + format);
  if (!receive || !evidenceInputs.includes(receive.with.path + "/runtime/product-flow.json")) {
    throw new Error("Linux runtime evidence disconnected from aggregation: " + format);
  }
}
const regularInstallRuns = linuxInstall.steps
  .filter(step => step.if !== "${{ inputs.scope == 'full' }}")
  .map(step => step.run ?? "").join("\n");
const packageArtifact = "linux-client-packages";
if (
  !linuxRuns.includes("--require-publishable") ||
  linuxRuns.includes("publish-electron-release.mjs") ||
  JSON.stringify(linuxInstall?.needs) !== JSON.stringify(["contract-preflight", "linux-packages"]) ||
  linuxInstall.strategy.matrix.format !== `\${{ inputs.scope == 'full' && fromJSON('["deb","rpm","flatpak"]') || fromJSON('["deb","rpm"]') }}` ||
  linuxInstall["runs-on"].at(-1) !== desktopWorkflow.jobs["linux-update-e2e"]["runs-on"].at(-1).replaceAll("matrix.backend", "matrix.format") ||
  JSON.stringify(linuxPublish?.needs) !== JSON.stringify(["linux-packages", "linux-install"]) ||
  !desktopWorkflow.jobs["aggregate-release"].needs.includes("linux-install") ||
  !installRuns.includes("flock -w 300 /var/lib/forgejo-runner/package-maintenance.lock") ||
  !installRuns.includes("verify-installed-linux-package.mjs") ||
  !linuxPublishRuns.includes("--require-publishable") ||
  !linuxPublishRuns.includes("publish-electron-release.mjs") ||
  /yarn/.test(regularInstallRuns + linuxPublishRuns) ||
  !installRuns.includes("prepare-linux-desktop-tests.sh") ||
  !packagingWorkflow.jobs["product-flow"].steps.some(s=>s.run?.includes("prepare-linux-desktop-tests.sh")) ||
  !readFileSync("build/scripts/ci/prepare-linux-desktop-tests.sh","utf8").includes("yarn workspaces focus @myoxus-test/electron") ||
  /release\.linux\.packages|run-release-linux-packages|make-linux/.test(installRuns + linuxPublishRuns)
) throw new Error("Linux release must build once, install on both dedicated runners and gate publication/aggregation");
if (String(linuxInstall.if) !== String(linuxJob.if) ||
    String(linuxPublish.if) !== "${{ inputs.scope == 'clients' || inputs.scope == 'linux' }}")
  throw new Error("Linux installation/publication scope routing regressed");
for (const [job, direction] of [[linuxJob, "upload"], [linuxInstall, "download"], [linuxPublish, "download"]]) {
  if (!job.steps.some(step => String(step.uses ?? "").includes(`${direction}-artifact@`) &&
      step.with?.name === packageArtifact && step.with?.path === (direction === "upload" ? "dist/release-linux/" : "dist/release-linux")))
    throw new Error(`Linux ${direction} must consume the same-run named package set`);
}
const preflight = desktopWorkflow.jobs["contract-preflight"];
const fullOnly = "${{ inputs.scope == 'full' }}";
const {runDigest} = require("./build/scripts/ci/desktop-run-contract.mjs");
const identity = {GITHUB_RUN_ID:"21", GITHUB_RUN_NUMBER:"17", GITHUB_SHA:"a".repeat(40),
  GITHUB_REPOSITORY:"myoxus/myoxus", BUILD_TYPE:"stable", MYOXUS_RELEASE_VERSION:"1.2.3"};
for (const key of Object.keys(identity)) {
  evidenceAssert.notEqual(runDigest(identity), runDigest({...identity, [key]:identity[key]+"1"}));
  evidenceAssert.throws(() => runDigest({...identity, [key]:""}));
}
const allowedDesktopInputs = new Set(["vars.MYOXUS_AUTOMATION_ENABLED", "secrets.MYOXUS_RELEASE_TOKEN",
  "secrets.APPLE_SIGNING_IDENTITY", "secrets.APPLE_ID", "secrets.APPLE_PASSWORD", "secrets.APPLE_TEAM_ID",
  "secrets.WINDOWS_SIGNING_PFX_BASE64", "secrets.WINDOWS_SIGNING_PFX_PASSWORD"]);
for (const workflow of [desktopWorkflow, packagingWorkflow]) {
  const serialized = JSON.stringify(workflow);
  for (const [field] of serialized.matchAll(/\b(?:vars|secrets)\.\w+/g))
    evidenceAssert.ok(allowedDesktopInputs.has(field), "Unexpected external Electron dependency: " + field);
  evidenceAssert.doesNotMatch(serialized,/\b(?:vars|secrets)\s*\[/);
}
const replay = packagingWorkflow.jobs;
evidenceAssert.equal(packagingWorkflow.on.workflow_dispatch.inputs.product_run.default,"");
for (const [key,job] of Object.entries(replay)) {
  if (!key.startsWith("product-")) {
    evidenceAssert.match(job.if,/^\$\{\{ !inputs\.product_run && /,key);
  } else {
    evidenceAssert.doesNotMatch(JSON.stringify(job),/publish-electron-release|secrets\.|vars\.|release-desktop\.yml/);
  }
}
evidenceAssert.equal(replay["product-stack"].steps.find(s=>s.id==="stack").run,"bash build/scripts/ci/desktop-product-stack.sh up");
evidenceAssert.deepEqual(replay["product-cleanup"].needs,["product-stack","product-flow"]);
evidenceAssert.match(replay["product-cleanup"].if,/always\(\).*outputs.fixture/);
evidenceAssert.ok(replay["product-cleanup"].steps.some(s=>s.run==="bash build/scripts/ci/desktop-product-stack.sh down"));
const targets=["deb","flatpak","macos","rpm","windows"];
evidenceAssert.deepEqual(replay["product-flow"].strategy.matrix.include.map(row=>row.target).sort(),targets);
for(const target of targets) {
  const receive=replay["product-aggregate"].steps.filter(s=>s.uses?.includes("download-artifact@") && s.with.name==="product-"+target);
  evidenceAssert.equal(receive.length,1);
  evidenceAssert.deepEqual(receive[0].with,{name:"product-"+target,path:"dist/records/"+target});
}
const stackScript=readFileSync("build/scripts/ci/desktop-product-stack.sh","utf8");
for(const required of ["docker-compose.test.yml","docker-compose.desktop-test.yml","seed-test-users.sh --desktop-product","compose down --volumes","trap remove_stack EXIT","verify-desktop-stack.mjs"])
  evidenceAssert.ok(stackScript.includes(required),required);
for(const run of replay["product-flow"].steps.filter(s=>s.env?.E2E_USER_EMAIL)) {
  for(const [name,field] of Object.entries({ MYOXUS_PRODUCT_STACK_ID:"fixture", MYOXUS_PRODUCT_CERTIFICATE:"certificate",
      MYOXUS_API_URL:"origin", MYOXUS_FRONTEND_URL:"origin", E2E_USER_PASSWORD:"password" }))
    evidenceAssert.equal(run.env[name], "${{ needs.product-stack.outputs."+field+" }}");
}
evidenceAssert.equal(preflight.steps.find(step => step.id === "stack")?.run, "bash build/scripts/ci/desktop-product-stack.sh up");
for (const id of ["contract", "stack"])
  evidenceAssert.equal(preflight.steps.find(step => step.id === id)?.if, fullOnly);
const cleanupProduct = desktopWorkflow.jobs["cleanup-product-stack"];
evidenceAssert.match(cleanupProduct.if,/always\(\).*inputs.scope == 'full'/);
evidenceAssert.ok(cleanupProduct.steps.some(s => s.run === "bash build/scripts/ci/desktop-product-stack.sh down"));
for (const key of ["linux-install","macos-unsigned-test","macos-packages","windows-unsigned-test","windows-packages"]) {
  const job = desktopWorkflow.jobs[key];
  evidenceAssert.ok(cleanupProduct.needs.includes(key));
  const runtime = job.steps.filter(s => s.env?.MYOXUS_PRODUCT_STACK_ID);
  evidenceAssert.equal(runtime.length, 1);
  for (const [name, field] of Object.entries({ MYOXUS_PRODUCT_STACK_ID:"fixture", MYOXUS_PRODUCT_CERTIFICATE:"certificate",
      MYOXUS_API_URL:"origin", MYOXUS_FRONTEND_URL:"origin", E2E_USER_PASSWORD:"password" })) {
    evidenceAssert.equal(runtime[0].env[name], "${{ needs.contract-preflight.outputs."+field+" }}");
  }
  if (["linux-install","windows-packages"].includes(key)) evidenceAssert.equal(runtime[0].if,fullOnly);
}
for (const [producer,consumer,artifact] of [
  ["linux-packages","aggregate-release","linux-client-packages"],
  ["macos-packages","aggregate-release","desktop-macos-x64"],
  ["macos-packages","aggregate-release","desktop-macos-arm64"],
  ["windows-packages","aggregate-release","desktop-windows-x64"],
  ["aggregate-release","publish-release","desktop-approved"],
]) {
  for (const [key,action] of [[producer,"upload"],[consumer,"download"]]) {
    const matches = desktopWorkflow.jobs[key].steps.filter(step => step.uses?.includes(action+"-artifact@") &&
      step.with.name.replace("${{ matrix.arch }}",artifact.split("-").at(-1)) === artifact);
    evidenceAssert.equal(matches.length, 1, key + ": " + artifact);
    evidenceAssert.equal(matches[0].with["run-id"], undefined);
    evidenceAssert.ok(matches[0].with.path.startsWith("dist/"));
    if (action === "upload") evidenceAssert.equal(matches[0].with["if-no-files-found"],"error");
  }
}

const linuxWrapper = readFileSync(
  "build/scripts/ci/run-release-linux-packages.sh",
  "utf8",
);
const immutableInstalls = linuxWrapper.match(/yarn install --immutable/g) ?? [];
if (immutableInstalls.length !== 1) {
  throw new Error(
    `Linux package wrapper must install exactly once; got ${immutableInstalls.length}`,
  );
}
NODE

section "macOS runtime download continuity"
node --input-type=module - "$tmpdir/archive" <<'NODE'
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { fetchArchive } from "./build/scripts/ci/prepare-macos-electron-runtime.mjs";
const file = process.argv[2];
const offsets = [];
await fetchArchive("https://example.invalid/", file, (_,args) => {
  offsets.push(args[args.indexOf("--continue-at")+1]);
  if (offsets.length===1) {
    writeFileSync(file,"abc");
    throw Object.assign(new Error("timeout"), {status:28});
  }
});
assert.deepEqual(offsets,["0","3"]);
for (const status of [22,28]) {
  let calls=0;
  writeFileSync(file,"");
  await assert.rejects(fetchArchive("https://example.invalid/",file,()=>{
    calls++;
    if(status===22)writeFileSync(file,"error");
    throw Object.assign(new Error("stop"), {status});
  }),/stop/);
  assert.equal(calls,1);
}
for (const [source, count] of [
  [".forgejo/workflows/electron-packaging.yml",1],
  [".forgejo/workflows/release-desktop.yml",2],
  ["build/scripts/ci/run-release-macos-packages.sh",1],
  ["build/scripts/ci/run-electron-update-e2e.mjs",1],
]) assert.equal(readFileSync(source,"utf8").split("prepare-macos-electron-runtime.mjs").length-1,count,source);
NODE

section "Windows update installation ownership"
node --input-type=module <<'NODE'
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";
import vm from "node:vm";
const source = readFileSync("build/scripts/ci/run-electron-update-e2e.mjs", "utf8");
const start = source.indexOf("async function preflightWindowsFixture(");
const end = source.indexOf("\nasync function extractWindowsZip(", start);
assert.ok(start >= 0 && end > start);
for (const refuse of [true, false]) {
  const events = [], cleanup = [];
  const install = vm.runInNewContext(`${source.slice(start,end)}\ninstallWindowsNsis`, {
    Error, path, repoRoot: "/repo", sourceVersion: "9000.0.0", channel: "stable",
    productName: "Myoxus", evidenceDirectory: "/evidence",
    mkdir: async () => { events.push("mkdir"); },
    allFiles: async () => ["/owned/installed/Uninstall.exe"],
    run: async (command, args) => {
      assert.equal(command, "powershell");
      assert.ok(args.includes("-PreflightOnly"));
      assert.ok(args.includes("/repo/build/scripts/ci/verify-windows-client-install.ps1"));
      events.push("preflight");
      if (refuse) throw new Error("Foreign installation/registration exists");
    },
    runProcess: async ({command,args,timeoutMs}) => {
      assert.ok(timeoutMs > 0 && timeoutMs <= 180000);
      assert.ok(args.includes("/CurrentUser"));
      if (command.endsWith("Uninstall.exe")) {
        assert.ok(args.includes("_?=/owned/installed"));
        events.push("uninstall");
      } else events.push("install");
    },
  });
  if (refuse) {
    await assert.rejects(install("/fixture.exe", "/owned", cleanup), /Foreign installation/);
    assert.deepEqual(events, ["preflight"]);
    assert.equal(cleanup.length, 0);
  } else {
    const installed = await install("/fixture.exe", "/owned", cleanup);
    assert.equal(installed.executable, "/owned/installed/Myoxus.exe");
    assert.deepEqual(events, ["preflight","mkdir","install"]);
    assert.equal(cleanup.length, 1);
    await cleanup[0]();
    assert.deepEqual(events, ["preflight","mkdir","install","uninstall"]);
  }
}
const helper = source.slice(start, source.indexOf("async function installWindowsNsis(", start));
const portable = source.slice(end, source.indexOf("\nasync function removeKnownNativePredecessor(", end));
for (const refuse of [true, false]) {
  const events = [], cleanup = [];
  const extract = vm.runInNewContext(`${helper}\n${portable}\nextractWindowsZip`, {
    Error, path, process: {env:{}}, repoRoot: "/repo", sourceVersion: "9000.0.0", channel: "stable",
    productName: "Myoxus", evidenceDirectory: "/evidence",
    mkdir: async () => { events.push("mkdir"); },
    allFiles: async () => ["/owned/portable/Myoxus.exe"],
    run: async (command, args, options) => {
      assert.equal(command, "powershell");
      if (args.includes("-PreflightOnly")) {
        events.push("preflight");
        if (refuse) throw new Error("Foreign registration");
      } else if (args.includes("-RemoveOwnedProtocol")) {
        assert.equal(args[args.indexOf("-OwnedRoot") + 1], "/owned/portable");
        events.push("protocol-cleanup");
      } else {
        assert.equal(options.env.MYOXUS_UPDATE_ZIP, "/fixture.zip");
        events.push("extract");
      }
    },
  });
  if (refuse) {
    await assert.rejects(extract("/fixture.zip", "/owned", cleanup), /Foreign registration/);
    assert.deepEqual(events, ["preflight"]);
    assert.equal(cleanup.length, 0);
  } else {
    await extract("/fixture.zip", "/owned", cleanup);
    assert.deepEqual(events, ["preflight","mkdir","extract"]);
    assert.equal(cleanup.length, 1);
    await cleanup[0]();
    assert.deepEqual(events, ["preflight","mkdir","extract","protocol-cleanup"]);
  }
}
NODE

node --test build/scripts/ci/test-installed-linux-package.mjs

section "component release versions"
server_release="$(sed -n '/^  \[workspace.package\]$/,/^  \[/s/^  version = "\([^"]*\)"$/\1/p' server/Cargo.toml)"
frontend_release="$(node -p "require('./package.json').version")"
desktop_release="$(node -p "require('./client/apps/electron/package.json').version")"
node build/scripts/ci/verify-component-release-version.mjs \
  --component server \
  --release-ref "$server_release" >/dev/null
node build/scripts/ci/verify-component-release-version.mjs \
  --component frontends \
  --release-ref "$frontend_release" >/dev/null
node build/scripts/ci/verify-component-release-version.mjs \
  --component desktop \
  --release-ref "$desktop_release" >/dev/null
expect_failure frontend-release-version \
  node build/scripts/ci/verify-component-release-version.mjs \
  --component frontends \
  --release-ref 0.0.0-invalid
grep -q "does not match declared version ${frontend_release}" "$tmpdir/frontend-release-version.log"
expect_failure desktop-release-version \
  node build/scripts/ci/verify-component-release-version.mjs \
  --component desktop \
  --release-ref 0.0.0-invalid
grep -q "does not match declared version ${desktop_release}" "$tmpdir/desktop-release-version.log"

section "artifact staging"
mkdir -p "$tmpdir/source/sub"
printf 'report' >"$tmpdir/source/sub/report.txt"
CI_RUNNER_CACHE="$tmpdir/cache" \
  GITHUB_REPOSITORY=local/repo \
  GITHUB_RUN_NUMBER=7 \
  GITHUB_SHA=abc \
  bash build/scripts/ci/stage-runner-artifacts.sh "$tmpdir/source" dependency-health >/dev/null
test -f "$tmpdir/cache/artifacts/local/repo/dependency-health/7-abc/sub/report.txt"
(
  export CI_RUNNER_CACHE="$tmpdir/cache" GITHUB_REPOSITORY=local/repo GITHUB_RUN_NUMBER=8 GITHUB_SHA=abc
  mkdir -p "$tmpdir/windows-find-bin"
  cat >"$tmpdir/windows-find-bin/find" <<'EOF'
#!/usr/bin/env bash
echo "FIND: Parameterformat falsch" >&2
exit 2
EOF
  chmod +x "$tmpdir/windows-find-bin/find"
  stage=(env PATH="$tmpdir/windows-find-bin:$PATH" bash build/scripts/ci/stage-runner-artifacts.sh "$tmpdir/source" windows-client-release)
  "${stage[@]}" >/dev/null
  "${stage[@]}" >/dev/null
  printf 'replacement' > "$tmpdir/source/sub/report.txt"
  expect_failure conflicting-stage "${stage[@]}"
  grep -qx report "$tmpdir/cache/artifacts/local/repo/windows-client-release/8-abc/sub/report.txt"
)
mkdir -p "$tmpdir/empty-source"
expect_failure empty-stage bash build/scripts/ci/stage-runner-artifacts.sh "$tmpdir/empty-source"
grep -q 'No artifact files found' "$tmpdir/empty-stage.log"

section "artifact list CRLF normalization"
mkdir -p "$tmpdir/artifact-list" "$tmpdir/crlf-bin"
printf 'fixture' >"$tmpdir/artifact-list/report.txt"
cat >"$tmpdir/crlf-bin/sort" <<'EOF'
#!/usr/bin/env bash
while IFS= read -r line; do
  printf '%s\r\n' "$line"
done
EOF
chmod +x "$tmpdir/crlf-bin/sort"
PATH="$tmpdir/crlf-bin:$PATH" \
  bash build/scripts/ci/list-artifact-files.sh "$tmpdir/artifact-list" \
    >"$tmpdir/artifact-list.txt"
if grep -q $'\r' "$tmpdir/artifact-list.txt"; then
  echo "Artifact file listing retained a Windows CR delimiter" >&2
  exit 1
fi
grep -Fqx "$tmpdir/artifact-list/report.txt" "$tmpdir/artifact-list.txt"

section "empty Yarn audit output contract"
node build/scripts/ci/audit-gradle-locks-osv.mjs --self-test
mkdir -p "$tmpdir/audit-bin"
cat >"$tmpdir/audit-bin/yarn" <<'EOF'
#!/usr/bin/env bash
exit "${FAKE_YARN_AUDIT_EXIT:-0}"
EOF
chmod +x "$tmpdir/audit-bin/yarn"
PATH="$tmpdir/audit-bin:$PATH" \
  AUDIT_OUTPUT="$tmpdir/clean-yarn-audit.json" \
  bash build/scripts/ci/yarn-audit-local.sh >/dev/null
grep -q '"type":"audit-summary"' "$tmpdir/clean-yarn-audit.json"
grep -q '"result":"clean"' "$tmpdir/clean-yarn-audit.json"
expect_failure empty-yarn-audit-failure \
  env PATH="$tmpdir/audit-bin:$PATH" \
    FAKE_YARN_AUDIT_EXIT=2 \
    AUDIT_OUTPUT="$tmpdir/failed-yarn-audit.json" \
    bash build/scripts/ci/yarn-audit-local.sh
grep -q '^audit-command-failed-without-advisory-report: exit 2$' \
  "$tmpdir/failed-yarn-audit.json"

section "artifact directory preparation"
mkdir -p dist/ci/test-stale
printf 'stale' >dist/ci/test-stale/old.txt
bash build/scripts/ci/prepare-artifact-dir.sh dist/ci/test-stale
test -d dist/ci/test-stale
test ! -e dist/ci/test-stale/old.txt
rmdir dist/ci/test-stale
expect_failure refuse-clean bash build/scripts/ci/prepare-artifact-dir.sh "$tmpdir/refuse-clean"
grep -q 'Refusing to clean artifact directory outside dist/' "$tmpdir/refuse-clean.log"

section "runner cache env contract"
CI_RUNNER_CACHE=/var/cache/ci-runner \
  COREPACK_HOME=/var/cache/ci-runner/corepack \
  YARN_CACHE_FOLDER=/var/cache/ci-runner/yarn \
  CARGO_HOME=/var/cache/ci-runner/cargo \
  RUSTUP_HOME=/var/cache/ci-runner/rustup \
  ELECTRON_CACHE=/var/cache/ci-runner/electron \
  PLAYWRIGHT_BROWSERS_PATH=/var/cache/ci-runner/playwright \
  RUNNER_CACHE_WRITE_SMOKE=false \
  bash build/scripts/ci/verify-runner-cache-env.sh >/dev/null
expect_failure cache-env \
  env CI_RUNNER_CACHE=/tmp/ci-runner \
  RUNNER_CACHE_WRITE_SMOKE=false \
  bash build/scripts/ci/verify-runner-cache-env.sh

section "test quality ratchet"
cat >"$tmpdir/quality-ratchet-bad.diff" <<'EOF'
diff --git a/client/libs/core/src/example.spec.ts b/client/libs/core/src/example.spec.ts
--- a/client/libs/core/src/example.spec.ts
+++ b/client/libs/core/src/example.spec.ts
@@ -0,0 +1,3 @@
+test.skip('must not land', () => {});
+test.only('focused test must not land', () => {});
+expect(result).ok();
EOF
expect_failure quality-ratchet \
  node build/scripts/ci/audit-test-quality.mjs --ratchet --diff-file "$tmpdir/quality-ratchet-bad.diff"
grep -q 'test.skip' "$tmpdir/quality-ratchet.out"
grep -q 'test.only' "$tmpdir/quality-ratchet.out"
cat >"$tmpdir/quality-ratchet-report-only.diff" <<'EOF'
diff --git a/client/libs/core/src/example.spec.ts b/client/libs/core/src/example.spec.ts
--- a/client/libs/core/src/example.spec.ts
+++ b/client/libs/core/src/example.spec.ts
@@ -0,0 +1 @@
+expect(value).toBeTruthy();
EOF
node build/scripts/ci/audit-test-quality.mjs --ratchet --diff-file "$tmpdir/quality-ratchet-report-only.diff" >/dev/null
mkdir -p "$tmpdir/quality-budget-fixture/client/libs/core/src"
cat >"$tmpdir/quality-budget-fixture/client/libs/core/src/example.spec.ts" <<'EOF'
test('has a weak assertion for the budget fixture', () => {
  expect(value).toBeTruthy();
});
EOF
cat >"$tmpdir/quality-budget-fail.json" <<'EOF'
{
  "schema_version": 1,
  "policy": { "mode": "fixture" },
  "jsTs": {
    "domains": {
      "core-unit": {
        "test_only": 0,
        "test_skip": 0,
        "catch_null": 0,
        "truthy": 0,
        "bare_ok": 0
      }
    }
  }
}
EOF
expect_failure quality-budget \
  node build/scripts/ci/audit-test-quality.mjs \
    --check-budgets \
    --scan-root "$tmpdir/quality-budget-fixture/client" \
    --budget-file "$tmpdir/quality-budget-fail.json"
grep -q 'core-unit toBeTruthy' "$tmpdir/quality-budget.out"
cat >"$tmpdir/quality-budget-pass.json" <<'EOF'
{
  "schema_version": 1,
  "policy": { "mode": "fixture" },
  "jsTs": {
    "domains": {
      "core-unit": {
        "test_only": 0,
        "test_skip": 0,
        "catch_null": 0,
        "truthy": 1,
        "bare_ok": 0
      }
    }
  }
}
EOF
node build/scripts/ci/audit-test-quality.mjs \
  --check-budgets \
  --scan-root "$tmpdir/quality-budget-fixture/client" \
  --budget-file "$tmpdir/quality-budget-pass.json" >/dev/null

section "rust test quality ratchet"
cat >"$tmpdir/rust-quality-ratchet-bad.diff" <<'EOF'
diff --git a/server/crates/api/tests/example_test.rs b/server/crates/api/tests/example_test.rs
--- a/server/crates/api/tests/example_test.rs
+++ b/server/crates/api/tests/example_test.rs
@@ -0,0 +1,2 @@
+cleanup_test_data().await.ok();
+delete_rows().ok();
EOF
expect_failure rust-quality-ratchet \
  node build/scripts/test/rust-quality-ratchet.mjs --diff-file "$tmpdir/rust-quality-ratchet-bad.diff"
grep -q 'cleanup_test_data' "$tmpdir/rust-quality-ratchet.out"
cat >"$tmpdir/rust-quality-ratchet-allowed.diff" <<'EOF'
diff --git a/server/crates/api/tests/example_test.rs b/server/crates/api/tests/example_test.rs
--- a/server/crates/api/tests/example_test.rs
+++ b/server/crates/api/tests/example_test.rs
@@ -0,0 +1 @@
+cleanup_optional_rows().await.ok(); // myoxus-allow-cleanup-ok: optional rows may already be gone
EOF
node build/scripts/test/rust-quality-ratchet.mjs --diff-file "$tmpdir/rust-quality-ratchet-allowed.diff" >/dev/null
mkdir -p "$tmpdir/rust-budget-fixture/server/crates/api/tests"
cat >"$tmpdir/rust-budget-fixture/server/crates/api/tests/example_test.rs" <<'EOF'
#[test]
fn cleanup_fixture() {
    cleanup_rows().ok();
}
EOF
cat >"$tmpdir/rust-budget-fail.json" <<'EOF'
{
  "schema_version": 1,
  "policy": { "mode": "fixture" },
  "rust": {
    "crates": {
      "api": {
        "rust_cleanup_ok": 0
      }
    }
  }
}
EOF
expect_failure rust-quality-budget \
  node build/scripts/test/rust-quality-ratchet.mjs \
    --check-budgets \
    --scan-root "$tmpdir/rust-budget-fixture/server" \
    --budget-file "$tmpdir/rust-budget-fail.json"
grep -q 'api rust_cleanup_ok' "$tmpdir/rust-quality-budget.out"
cat >"$tmpdir/rust-budget-pass.json" <<'EOF'
{
  "schema_version": 1,
  "policy": { "mode": "fixture" },
  "rust": {
    "crates": {
      "api": {
        "rust_cleanup_ok": 1
      }
    }
  }
}
EOF
node build/scripts/test/rust-quality-ratchet.mjs \
  --check-budgets \
  --scan-root "$tmpdir/rust-budget-fixture/server" \
  --budget-file "$tmpdir/rust-budget-pass.json" >/dev/null

section "matrix changed tier filter"
build/scripts/test/run.sh \
  --files server/crates/api/src/graphql/schema.rs \
  --only-tier integration \
  --dry-run \
  --json >"$tmpdir/changed-integration-only.json"
node -e '
const fs = require("node:fs");
const data = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
const ids = data.selected.map((suite) => suite.id);
if (!ids.includes("api.integration.quick")) throw new Error("missing api.integration.quick");
if (ids.includes("server.rust.check")) throw new Error("server.rust.check leaked into integration-only selection");
if (!data.selected.every((suite) => suite.tier === "integration")) throw new Error("non-integration suite selected");
' "$tmpdir/changed-integration-only.json"
build/scripts/test/run.sh \
  --files server/crates/api/src/websocket/handlers/doc.rs \
  --only-tier integration \
  --dry-run \
  --json >"$tmpdir/sync-integration-only.json"
node -e '
const fs = require("node:fs");
const data = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
const ids = data.selected.map((suite) => suite.id);
if (!ids.includes("api.integration.quick")) throw new Error("sync change lost api.integration.quick");
if (!ids.includes("api.sync-load.protocol")) throw new Error("sync change lost api.sync-load.protocol");
if (!data.selected.every((suite) => suite.tier === "integration")) throw new Error("non-integration suite selected for sync change");
' "$tmpdir/sync-integration-only.json"
build/scripts/test/run.sh \
  --files server/crates/domain/src/lib.rs \
  --only-tier integration \
  --dry-run \
  --json >"$tmpdir/domain-integration-only.json"
node -e '
const fs = require("node:fs");
const data = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
const expected = [
  "api.integration.quick", "server.auth.integration.quick",
  "server.config.integration.quick", "server.calendar.integration.quick",
  "server.git-sync.integration.quick", "server.organization.integration.quick",
  "server.documents.integration.quick", "server.storage.integration.quick",
];
require("node:assert/strict").deepEqual(data.selected.map(suite => suite.id).sort(), expected.sort());
' "$tmpdir/domain-integration-only.json"

section "release artifact manifest"
mkdir -p "$tmpdir/release/linux" "$tmpdir/release/sbom"
printf 'deb' >"$tmpdir/release/linux/myoxus-0.40.0-stable-linux-x64.deb"
printf 'rpm' >"$tmpdir/release/linux/myoxus-0.40.0-stable-linux-x64.rpm"
printf 'flatpak' >"$tmpdir/release/linux/myoxus-0.40.0-stable-linux-x64.flatpak"
cat >"$tmpdir/release/sbom/myoxus-desktop-0.40.0.cdx.json" <<'EOF'
{
  "bomFormat": "CycloneDX",
  "specVersion": "1.5",
  "version": 1,
  "metadata": { "component": { "type": "application", "name": "myoxus-desktop", "version": "0.40.0" } },
  "components": [
    { "type": "framework", "name": "electron", "version": "44.4.5" },
    { "type": "library", "name": "mediabunny", "version": "1.50.9" }
  ]
}
EOF
bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/release"
grep -q 'linux/myoxus-0.40.0-stable-linux-x64.deb' "$tmpdir/release/ARTIFACTS.md"
grep -q 'sbom/myoxus-desktop-0.40.0.cdx.json' "$tmpdir/release/ARTIFACTS.md"
mkdir -p "$tmpdir/empty-artifacts"
expect_failure empty-artifacts bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/empty-artifacts"
grep -q 'No artifact files found' "$tmpdir/empty-artifacts.log"

section "release checksums"
mkdir -p "$tmpdir/release/linux/space dir"
printf 'deb2' >"$tmpdir/release/linux/space dir/app spaced.deb"
GITHUB_REPOSITORY=local/repo \
  GITHUB_RUN_NUMBER=7 \
  GITHUB_SHA=abc \
  GITHUB_REF_NAME=v1.2.3 \
  RELEASE_REF=v1.2.3 \
  bash build/scripts/ci/write-release-summary.sh "$tmpdir/release"
grep -q 'release ref: v1.2.3' "$tmpdir/release/RELEASE.md"
grep -q 'linux/myoxus-0.40.0-stable-linux-x64.deb' "$tmpdir/release/RELEASE.md"
bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/release"
grep -q 'RELEASE.md' "$tmpdir/release/ARTIFACTS.md"
bash build/scripts/ci/verify-artifact-manifest.sh "$tmpdir/release" >/dev/null
cp "$tmpdir/release/ARTIFACTS.md" "$tmpdir/release/ARTIFACTS.partial.md"
printf 'missing' >"$tmpdir/release/linux/missing.deb"
expect_failure manifest bash build/scripts/ci/verify-artifact-manifest.sh "$tmpdir/release" ARTIFACTS.partial.md
grep -q 'Artifact manifest does not list' "$tmpdir/manifest.log"
rm "$tmpdir/release/linux/missing.deb" "$tmpdir/release/ARTIFACTS.partial.md"
bash build/scripts/ci/write-sha256sums.sh "$tmpdir/release"
grep -q 'linux/myoxus-0.40.0-stable-linux-x64.deb' "$tmpdir/release/SHA256SUMS"
grep -q 'linux/space dir/app spaced.deb' "$tmpdir/release/SHA256SUMS"
grep -q 'ARTIFACTS.md' "$tmpdir/release/SHA256SUMS"
bash build/scripts/ci/verify-sha256sums.sh "$tmpdir/release" >/dev/null
rm "$tmpdir/release/linux/space dir/app spaced.deb"
expect_failure invalid-release-epoch \
  env SOURCE_DATE_EPOCH=0junk \
  node build/scripts/ci/write-desktop-release-metadata.mjs \
    --release-dir "$tmpdir/release" \
    --version 0.40.0 \
    --channel stable \
    --scope linux \
    --source-commit 0000000000000000000000000000000000000000 \
    --sbom "$tmpdir/release/sbom/myoxus-desktop-0.40.0.cdx.json"
grep -q 'SOURCE_DATE_EPOCH must be a non-negative integer' \
  "$tmpdir/invalid-release-epoch.log"
SOURCE_DATE_EPOCH=0 node build/scripts/ci/write-desktop-release-metadata.mjs \
  --release-dir "$tmpdir/release" \
  --version 0.40.0 \
  --channel stable \
  --scope linux \
  --source-commit 0000000000000000000000000000000000000000 \
  --sbom "$tmpdir/release/sbom/myoxus-desktop-0.40.0.cdx.json"
bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/release"
bash build/scripts/ci/write-sha256sums.sh "$tmpdir/release"
bash build/scripts/ci/verify-release-artifacts.sh "$tmpdir/release"
expect_failure linux-not-publishable \
  node build/scripts/ci/verify-desktop-release-metadata.mjs \
    --release-dir "$tmpdir/release" \
    --require-publishable
grep -q 'Desktop release is not publishable' \
  "$tmpdir/linux-not-publishable.log"
SOURCE_DATE_EPOCH=0 node build/scripts/ci/write-desktop-release-metadata.mjs \
  --release-dir "$tmpdir/release" \
  --version 0.40.0 \
  --channel stable \
  --scope linux \
  --source-commit 0000000000000000000000000000000000000000 \
  --source-repository myoxus/myoxus \
  --builder-id https://git.blume29.de/myoxus/myoxus/actions/runs/41 \
  --run-id 41 \
  --sbom "$tmpdir/release/sbom/myoxus-desktop-0.40.0.cdx.json"
bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/release"
bash build/scripts/ci/write-sha256sums.sh "$tmpdir/release"
node build/scripts/ci/verify-desktop-release-metadata.mjs \
  --release-dir "$tmpdir/release" \
  --require-publishable
cp "$tmpdir/release/desktop-release.json" \
  "$tmpdir/release/desktop-release.valid.json"
jq '.artifacts[0].platform = "windows"' \
  "$tmpdir/release/desktop-release.valid.json" \
  >"$tmpdir/release/desktop-release.json"
expect_failure release-identity-tamper \
  node build/scripts/ci/verify-desktop-release-metadata.mjs \
    --release-dir "$tmpdir/release"
grep -q 'identity fields disagree' "$tmpdir/release-identity-tamper.log"
mv "$tmpdir/release/desktop-release.valid.json" \
  "$tmpdir/release/desktop-release.json"
printf 'tamper' >>"$tmpdir/release/linux/myoxus-0.40.0-stable-linux-x64.deb"
expect_failure tamper bash build/scripts/ci/verify-sha256sums.sh "$tmpdir/release"

section "Windows release artifact contract without POSIX find"
bash build/scripts/ci/test-windows-release-contract.sh

section "Linux package collection"
mkdir -p "$tmpdir/electron-out"/{deb,rpm,flatpak} "$tmpdir/collected"
printf 'stale' >"$tmpdir/electron-out/stale.deb"
printf 'deb' >"$tmpdir/electron-out/deb/app.deb"
printf 'rpm' >"$tmpdir/electron-out/rpm/app.rpm"
printf 'flatpak' >"$tmpdir/electron-out/flatpak/app.flatpak"
bash build/scripts/ci/collect-linux-packages.sh "$tmpdir/electron-out" "$tmpdir/collected" >/dev/null
test -f "$tmpdir/collected/app.deb"
test -f "$tmpdir/collected/app.rpm"
test -f "$tmpdir/collected/app.flatpak"
test "$(cat "$tmpdir/collected/app.deb")" = 'deb'
mkdir -p "$tmpdir/incomplete-electron-out/deb" "$tmpdir/incomplete-collected"
printf 'deb' >"$tmpdir/incomplete-electron-out/deb/app.deb"
expect_failure incomplete-collect bash build/scripts/ci/collect-linux-packages.sh "$tmpdir/incomplete-electron-out" "$tmpdir/incomplete-collected"
grep -q 'Expected exactly one current rpm artifact' "$tmpdir/incomplete-collect.log"

section "native server build artifacts"
mkdir -p "$tmpdir/server/config" \
  "$tmpdir/server/templates/mail" \
  "$tmpdir/server/templates/pdf" \
  "$tmpdir/server/templates/html" \
  "$tmpdir/server/templates/presentations" \
  "$tmpdir/server/templates/diagrams" \
  "$tmpdir/server/templates/features/base" \
  "$tmpdir/server/templates/databases" \
  "$tmpdir/server/templates/assistants" \
  "$tmpdir/server/templates/documents" \
  "$tmpdir/server/static/fonts" \
  "$tmpdir/server/static/icc" \
  "$tmpdir/ops/systemd" \
  "$tmpdir/server-target/release" \
  "$tmpdir/server-build/bundle/myoxus-server-linux-x64/bin"
printf '[workspace]\n' >"$tmpdir/server/Cargo.toml"
printf 'default' >"$tmpdir/server/config/default.yaml"
printf 'local example' >"$tmpdir/server/config/local.yaml.example"
printf 'feature' >"$tmpdir/server/config/features.user.yaml"
printf 'do-not-copy' >"$tmpdir/server/config/local.yaml"
printf 'mail authoring only' >"$tmpdir/server/templates/mail/sign-in.html"
printf 'pdf authoring only' >"$tmpdir/server/templates/pdf/main.typ"
printf 'html authoring only' >"$tmpdir/server/templates/html/public_page.html.tera"
printf 'presentation authoring only' >"$tmpdir/server/templates/presentations/clean.zip"
printf 'diagram authoring only' >"$tmpdir/server/templates/diagrams/mermaid.zip"
printf 'native authoring only' >"$tmpdir/server/templates/databases/catalog.yaml"
printf 'native authoring only' >"$tmpdir/server/templates/assistants/catalog.yaml"
printf 'native authoring only' >"$tmpdir/server/templates/documents/source.zip"
printf '{}\n' >"$tmpdir/server/static/fonts/manifest.json"
printf 'icc' >"$tmpdir/server/static/icc/sRGB-v4.icc"
printf '[Service]\nExecStart=/usr/local/bin/myoxus-server\n' >"$tmpdir/ops/systemd/myoxus-api.service"
printf 'RUN_MODE=production\n' >"$tmpdir/ops/systemd/myoxus.env.example"
printf 'server' >"$tmpdir/server-target/release/server"
printf 'compiler' >"$tmpdir/server-target/release/myoxus-pdf-compiler"
# The compiled CLI is the native admission dependency. This bounded fixture
# emits real pinned ZIP/release files and checks their exact bytes on every read.
printf 'formatVersion: 1\n' >"$tmpdir/server/templates/features/base/manifest.yaml"
cat >"$tmpdir/server-target/release/myoxus-cli" <<'PYCLI'
#!/usr/bin/env python3
import hashlib, io, json, os, pathlib, sys, zipfile

def digest(data):
    return hashlib.sha256(data).hexdigest()

def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)

def encoded(value):
    # JSON is a supported YAML subset; production bytes come from the native CLI.
    return (json.dumps(value, indent=2) + "\n").encode()

args = sys.argv[1:]
assert args[:2] == ["templates", "feature-bundle"], args
operation = args[2]
options = {}
bundle_args = []
i = 3
while i < len(args):
    option = args[i]
    if option == "--release-base":
        options[option] = True
        i += 1
    elif option == "--bundle":
        bundle_args.append(args[i + 1])
        i += 2
    else:
        options[option] = args[i + 1]
        i += 2
root = pathlib.Path(options["--root"])

def pack_archive(bundle_id, version, payload_name, payload_bytes, capabilities, component):
    manifest = {"formatVersion": 1, "id": bundle_id, "version": version,
                "capabilities": capabilities,
                "components": [component],
                "files": {payload_name: digest(payload_bytes)}, "links": [], "exports": []}
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, "w", compression=zipfile.ZIP_STORED) as archive:
        for name, data in sorted({"manifest.yaml": encoded(manifest), payload_name: payload_bytes}.items()):
            entry = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            entry.external_attr = 0o100644 << 16
            archive.writestr(entry, data)
    archive_bytes = stream.getvalue()
    pin = {"id": bundle_id, "version": version, "sha256": digest(archive_bytes)}
    return pin, archive_bytes

if operation == "pack":
    if os.environ.get("MOCK_FEATURE_PACK_FAILURE") == "1":
        sys.exit("explicit native Feature pack failure")
    assert options["--release-base"]
    if "--shipped-manifest" in options:
        assert "--manifest" not in options and not bundle_args
        shipped_path = root / options["--shipped-manifest"]
        assert shipped_path.is_file(), f"missing shipped manifest: {shipped_path}"
        shipped = json.loads(shipped_path.read_text())
        assert shipped["formatVersion"] == 1
        base_manifest_rel = shipped["base"]
        extra_manifests = list(shipped.get("bundles", []))
    else:
        base_manifest_rel = options["--manifest"]
        extra_manifests = list(bundle_args)
    assert (root / base_manifest_rel).is_file()
    output = pathlib.Path(options["--output"])
    core = b'format_version: 1\nid: myoxus.project.task-core\nversion: 1.0.0\nfields: []\nroles: []\n'
    base_pin, base_bytes = pack_archive(
        "myoxus.features.base", "1.0.0", "native/core.yaml", core, {"database": 1},
        {"id": "core", "kind": "taskCore", "path": "native/core.yaml",
         "sha256": digest(core), "nativeIdentity": {"id": "myoxus.project.task-core", "version": "1.0.0"}},
    )
    write(output / "templates/features" / base_pin["id"] / (base_pin["version"] + ".myoxus.zip"), base_bytes)
    bundle_pins = []
    for rel in extra_manifests:
        manifest_file = root / rel
        assert manifest_file.is_file(), f"missing shipped bundle manifest: {manifest_file}"
        meta = json.loads(manifest_file.read_text())
        svg = b'<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>'
        b_pin, b_bytes = pack_archive(
            meta["id"], meta["version"], "artwork/preview.svg", svg, {"artwork": 1},
            {"id": "preview", "kind": "artwork", "path": "artwork/preview.svg", "sha256": digest(svg)},
        )
        bundle_pins.append(b_pin)
        write(output / "templates/features" / b_pin["id"] / (b_pin["version"] + ".myoxus.zip"), b_bytes)
    release_doc = {"formatVersion": 1, "base": base_pin}
    catalog_doc = {"formatVersion": 1, "base": base_pin, "optional": [], "retained": []}
    if bundle_pins:
        release_doc["bundles"] = bundle_pins
        catalog_doc["bundles"] = bundle_pins
    release = encoded(release_doc)
    write(output / "templates/features/catalog.yaml", encoded(catalog_doc))
    write(output / "templates/features/release.yaml", release)
    write(output / "static/features/release.yaml", release)
    # Reproduce the native packer's private output modes, including nested dirs.
    for feature_root in (output / "templates/features", output / "static/features"):
        for entry in feature_root.rglob("*"):
            entry.chmod(0o700 if entry.is_dir() else 0o600)
        feature_root.chmod(0o700)
elif operation == "validate-release":
    release_bytes = pathlib.Path(options["--release-manifest"]).read_bytes()
    assert release_bytes == (root / "features/release.yaml").read_bytes(), "independent release expectation differs"
    release = json.loads(release_bytes)
    catalog = json.loads((root / "features/catalog.yaml").read_bytes())
    assert release["formatVersion"] == catalog["formatVersion"] == 1
    assert release["base"] == catalog["base"], "release/catalog pin differs"
    assert release.get("bundles", []) == catalog.get("bundles", []), "release/catalog shipped bundles differ"
    for pin in [release["base"], *release.get("bundles", [])]:
        archive_bytes = (root / "features" / pin["id"] / (pin["version"] + ".myoxus.zip")).read_bytes()
        assert digest(archive_bytes) == pin["sha256"], "Feature archive SHA mismatch"
        with zipfile.ZipFile(io.BytesIO(archive_bytes)) as archive:
            manifest = json.loads(archive.read("manifest.yaml"))
            assert manifest["id"] == pin["id"] and manifest["version"] == pin["version"]
            assert set(archive.namelist()) == {"manifest.yaml", *manifest["files"]}
            for name, checksum in manifest["files"].items():
                assert digest(archive.read(name)) == checksum, "native file SHA mismatch"
else:
    sys.exit("unexpected native CLI invocation")
PYCLI
chmod +x "$tmpdir/server-target/release/server" "$tmpdir/server-target/release/myoxus-cli" "$tmpdir/server-target/release/myoxus-pdf-compiler"
server_bundle="$tmpdir/server-build/bundle/myoxus-server-linux-x64"
SERVER_BINARY_NAMES="server myoxus-cli myoxus-pdf-compiler" \
  SERVER_BINARY_RENAMES="server:myoxus-server" \
  bash build/scripts/ci/collect-server-binaries.sh \
    "$tmpdir/server" \
    "$tmpdir/server-target/release" \
    "$server_bundle/bin" >/dev/null
bash build/scripts/ci/collect-server-runtime-assets.sh \
  "$tmpdir/server" \
  "$tmpdir/ops" \
  "$server_bundle" \
  "$tmpdir/server-target/release/myoxus-cli" >/dev/null
test -s "$server_bundle/config/default.yaml"
test -s "$server_bundle/config/local.yaml.example"
test -s "$server_bundle/config/features.user.yaml"
test ! -e "$server_bundle/config/local.yaml"
test -s "$server_bundle/static/fonts/manifest.json"
test -s "$server_bundle/static/icc/sRGB-v4.icc"
test -s "$server_bundle/templates/features/catalog.yaml"
test -s "$server_bundle/templates/features/myoxus.features.base/1.0.0.myoxus.zip"
cmp -s "$server_bundle/templates/features/release.yaml" "$server_bundle/static/features/release.yaml"
python3 - "$server_bundle" <<'PY_FEATURE_MODES'
import pathlib, stat, sys
bundle = pathlib.Path(sys.argv[1])
for root in (bundle / "templates/features", bundle / "static/features"):
    for entry in (root, *root.rglob("*")):
        expected = 0o755 if entry.is_dir() else 0o644
        actual = stat.S_IMODE(entry.stat().st_mode)
        assert actual == expected, f"Packaged asset mode {oct(actual)} != {oct(expected)}: {entry}"
PY_FEATURE_MODES
for native_family in databases assistants documents presentations diagrams workflows pdf mail html; do
  test ! -e "$server_bundle/templates/$native_family"
done
# Verify multi-bundle shipped.yaml packing alongside single-base fallback above.
mkdir -p "$tmpdir/server-multi"
cp -a "$tmpdir/server/." "$tmpdir/server-multi/"
mkdir -p "$tmpdir/server-multi/templates/features/diagrams"
printf '{"id":"myoxus.features.diagrams","version":"1.0.0"}\n' \
  >"$tmpdir/server-multi/templates/features/diagrams/manifest.yaml"
printf '{"formatVersion":1,"base":"features/base/manifest.yaml","bundles":["features/diagrams/manifest.yaml"]}\n' \
  >"$tmpdir/server-multi/templates/features/shipped.yaml"
multi_bundle="$tmpdir/server-build/bundle/myoxus-server-multi"
bash build/scripts/ci/collect-server-runtime-assets.sh \
  "$tmpdir/server-multi" \
  "$tmpdir/ops" \
  "$multi_bundle" \
  "$tmpdir/server-target/release/myoxus-cli" >/dev/null
test -s "$multi_bundle/templates/features/myoxus.features.base/1.0.0.myoxus.zip"
test -s "$multi_bundle/templates/features/myoxus.features.diagrams/1.0.0.myoxus.zip"
cmp -s "$multi_bundle/templates/features/release.yaml" "$multi_bundle/static/features/release.yaml"
python3 - "$multi_bundle" <<'PY_MULTI_FEATURE'
import json, pathlib, stat, sys
bundle = pathlib.Path(sys.argv[1])
release = json.loads((bundle / "static/features/release.yaml").read_text())
catalog = json.loads((bundle / "templates/features/catalog.yaml").read_text())
assert len(release["bundles"]) == 1 and release["bundles"][0]["id"] == "myoxus.features.diagrams"
assert catalog["bundles"] == release["bundles"]
for root in (bundle / "templates/features", bundle / "static/features"):
    for entry in (root, *root.rglob("*")):
        expected = 0o755 if entry.is_dir() else 0o644
        actual = stat.S_IMODE(entry.stat().st_mode)
        assert actual == expected, f"Multi-bundle packaged asset mode {oct(actual)} != {oct(expected)}: {entry}"
PY_MULTI_FEATURE
expect_failure rejected-native-feature-pack env MOCK_FEATURE_PACK_FAILURE=1 \
  bash build/scripts/ci/collect-server-runtime-assets.sh \
    "$tmpdir/server" "$tmpdir/ops" "$tmpdir/rejected-server-bundle" \
    "$tmpdir/server-target/release/myoxus-cli"
grep -q 'explicit native Feature pack failure' "$tmpdir/rejected-native-feature-pack.log"
test ! -e "$tmpdir/rejected-server-bundle/templates/features/catalog.yaml"
feature_archive="$server_bundle/templates/features/myoxus.features.base/1.0.0.myoxus.zip"
cp "$feature_archive" "$tmpdir/original-feature.zip"
printf tampered >>"$feature_archive"
expect_failure tampered-native-feature-archive \
  bash build/scripts/ci/create-server-bundle-archive.sh \
    "$tmpdir/server-build/bundle" myoxus-server-linux-x64 "$tmpdir/rejected-archives"
grep -q 'Feature archive SHA mismatch' "$tmpdir/tampered-native-feature-archive.log"
cp "$tmpdir/original-feature.zip" "$feature_archive"
cp "$server_bundle/static/features/release.yaml" "$tmpdir/original-feature-release.yaml"
printf 'wrong independent expectation' >"$server_bundle/static/features/release.yaml"
expect_failure wrong-native-feature-expectation \
  bash build/scripts/ci/create-server-bundle-archive.sh \
    "$tmpdir/server-build/bundle" myoxus-server-linux-x64 "$tmpdir/rejected-archives"
grep -q 'independent release expectation differs' "$tmpdir/wrong-native-feature-expectation.log"
cp "$tmpdir/original-feature-release.yaml" "$server_bundle/static/features/release.yaml"
test -x "$server_bundle/bin/myoxus-server"
test -x "$server_bundle/bin/myoxus-cli"
test -x "$server_bundle/bin/myoxus-pdf-compiler"
server_revision="$(git rev-parse HEAD)"
server_epoch="$(git show -s --format=%ct "$server_revision")"
server_version="$(cargo metadata --manifest-path server/Cargo.toml --format-version=1 --no-deps | python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "myoxus-api"))')"
bash build/scripts/release/assemble-server-legal.sh \
  "$server_bundle/legal" \
  "$server_revision" \
  "$server_version" \
  "$server_epoch" >/dev/null
test -s "$server_bundle/legal/sbom/server.cdx.json"
expect_failure missing-server-binary \
  env SERVER_BINARY_NAMES="missing-server" \
    bash build/scripts/ci/collect-server-binaries.sh \
      "$tmpdir/server" \
      "$tmpdir/server-target/release" \
      "$server_bundle/bin"
grep -q 'Missing server binary' "$tmpdir/missing-server-binary.log"
bash build/scripts/ci/create-server-bundle-archive.sh \
  "$tmpdir/server-build/bundle" \
  myoxus-server-linux-x64 \
  "$tmpdir/server-build/archives" >/dev/null
find "$tmpdir/server-build/archives" -type f \( -name '*.tar.zst' -o -name '*.tar.gz' \) | grep -q .
mkdir -p "$tmpdir/server-build/packages/deb" "$tmpdir/server-build/packages/rpm"
if command -v dpkg-deb >/dev/null 2>&1 && command -v rpmbuild >/dev/null 2>&1; then
  bash build/scripts/ci/package-server-deb.sh \
    "$server_bundle" \
    "$tmpdir/server-build/packages/deb" \
    "0.30.0+test" \
    amd64 >/dev/null
  bash build/scripts/ci/package-server-rpm.sh \
    "$server_bundle" "$tmpdir/server-build/packages/rpm" "0.30.0+test" x86_64 >/dev/null
  # V1P4-09: Verify SemVer prerelease tilde mapping (1.0.0-rc.1 -> 1.0.0~rc.1+git.<sha>)
  # succeeds in both DEB and RPM packagers while RPM retains its raw-hyphen rejection guard.
  mkdir -p "$tmpdir/rc-packages/deb" "$tmpdir/rc-packages/rpm"
  rc_server_version="1.0.0-rc.1"
  rc_tilde='~'
  rc_native_base="${rc_server_version/-/$rc_tilde}"
  rc_native_base="${rc_native_base//-/.}"
  rc_native_version="${rc_native_base}+git.0123456789ab"
  test "$rc_native_version" = "1.0.0~rc.1+git.0123456789ab"
  bash build/scripts/ci/package-server-deb.sh \
    "$server_bundle" \
    "$tmpdir/rc-packages/deb" \
    "$rc_native_version" \
    amd64 >/dev/null
  test -f "$tmpdir/rc-packages/deb/myoxus-server_${rc_native_version}_amd64.deb"
  bash build/scripts/ci/package-server-rpm.sh \
    "$server_bundle" \
    "$tmpdir/rc-packages/rpm" \
    "$rc_native_version" \
    x86_64 >/dev/null
  test -f "$tmpdir/rc-packages/rpm/myoxus-server-${rc_native_version}-1.x86_64.rpm"
  expect_failure rpm-rejects-raw-prerelease-hyphen \
    bash build/scripts/ci/package-server-rpm.sh \
      "$server_bundle" \
      "$tmpdir/rc-packages/rpm" \
      "1.0.0-rc.1+git.0123456789ab" \
      x86_64
  if command -v dpkg >/dev/null 2>&1; then
    dpkg --compare-versions "$rc_native_version" lt "1.0.0+git.0123456789ab"
  fi
  if command -v rpm >/dev/null 2>&1; then
    test "$(rpm --eval "%[v\"${rc_native_version}\" < v\"1.0.0+git.0123456789ab\"]")" = "1"
  fi
  verify_native_server_artifacts=true
else
  printf 'fake rpm fixture' >"$tmpdir/server-build/packages/rpm/myoxus-server-0.30.0+test-1.x86_64.rpm"
  printf 'fake deb fixture' >"$tmpdir/server-build/packages/deb/myoxus-server_0.30.0+test_amd64.deb"
  verify_native_server_artifacts=false
fi
GITHUB_REPOSITORY=local/repo \
  GITHUB_RUN_NUMBER=7 \
  GITHUB_SHA=abc \
  GITHUB_REF_NAME=wip \
  bash build/scripts/ci/write-server-build-summary.sh "$tmpdir/server-build"
grep -q 'bundle/myoxus-server-linux-x64/bin/myoxus-server' "$tmpdir/server-build/SERVER_BUILD.md"
grep -Fq -- '- sha: abc' "$tmpdir/server-build/SERVER_BUILD.md"
# The fixture above proves CI metadata precedence. Restore the local Git-derived
# identity before exercising the complete artifact verifier against local legal
# metadata.
bash build/scripts/ci/write-server-build-summary.sh "$tmpdir/server-build"
grep -Fq -- "- sha: $(git rev-parse HEAD)" "$tmpdir/server-build/SERVER_BUILD.md"
bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/server-build"
bash build/scripts/ci/write-sha256sums.sh "$tmpdir/server-build"
if $verify_native_server_artifacts; then
  (
    mkdir -p "$REPO_ROOT/output"
    relative_root=$(mktemp -d "$REPO_ROOT/output/native-server-fixture.XXXXXX")
    trap 'rm -rf "$relative_root"' EXIT
    ln -s "$tmpdir/server-build" "$relative_root/server-build"
    bash build/scripts/ci/verify-server-build-artifacts.sh "${relative_root#"$REPO_ROOT"/}/server-build"
  )
fi

section "dependency-health summary"
mkdir -p "$tmpdir/reports"
printf '{}\n' >"$tmpdir/reports/android-gradle-osv.json"
printf '{}\n' >"$tmpdir/reports/yarn-audit.json"
printf '{}\n' >"$tmpdir/reports/cargo-audit.json"
printf '{}\n' >"$tmpdir/reports/chrono-upstream-audit.json"
printf '{"blocked":[],"monitored":[],"retired":[]}\n' >"$tmpdir/reports/server-cargo-policy.json"
printf '{}\n' >"$tmpdir/reports/electron-cargo-audit.json"
printf '{}\n' >"$tmpdir/reports/electron-dependency-policy.json"
printf '{}\n' >"$tmpdir/reports/release-dependency-policy.json"
printf '# Duplicate dependency report\n' >"$tmpdir/reports/dep-duplicates-report.md"
printf 'Yjs compatibility PASS\n' >"$tmpdir/reports/yjs-compat.log"
cp docs/provenance-inventory.md "$tmpdir/reports/provenance-inventory.md"
bash build/scripts/ci/write-dependency-health-summary.sh "$tmpdir/reports" docs/provenance-inventory.md
bash build/scripts/ci/write-artifact-manifest.sh "$tmpdir/reports"
bash build/scripts/ci/verify-artifact-manifest.sh "$tmpdir/reports" >/dev/null
bash build/scripts/ci/verify-dependency-health-artifacts.sh "$tmpdir/reports"
grep -q 'yarn-audit.json' "$tmpdir/reports/summary.md"
grep -q 'release-blocking markers:' "$tmpdir/reports/summary.md"
grep -Fq -- "- commit: $(git rev-parse HEAD)" "$tmpdir/reports/summary.md"
for lockfile in yarn.lock Cargo.lock server/Cargo.lock; do
  lock_digest="$(sha256sum "$lockfile" | cut -d' ' -f1)"
  grep -Fq "| \`$lockfile\` | \`$lock_digest\` |" "$tmpdir/reports/summary.md"
done

section "cache prune dry-run"
maintenance_workflow=".forgejo/workflows/runner-maintenance.yml"
grep -Fq 'timeout-minutes: 120' "$maintenance_workflow"
grep -Fq 'SCHEDULED_BUILDX_MAX_USED_SPACE: "64gb"' "$maintenance_workflow"
grep -Fq 'SCHEDULED_BUILDX_MIN_FREE_SPACE: "64gb"' "$maintenance_workflow"
grep -Fq -- '--max-used-space "$SCHEDULED_BUILDX_MAX_USED_SPACE"' "$maintenance_workflow"
grep -Fq -- '--min-free-space "$SCHEDULED_BUILDX_MIN_FREE_SPACE"' "$maintenance_workflow"
grep -Fq -- '--keep-storage "$SCHEDULED_BUILDER_KEEP_STORAGE"' "$maintenance_workflow"
grep -Fq 'SCHEDULED_IMAGE_RETENTION_HOURS: "24"' "$maintenance_workflow"
! grep -Fq 'SCHEDULED_DOCKER_RETENTION_HOURS: "168"' "$maintenance_workflow"
mkdir -p \
  "$tmpdir/runner-cache/artifacts/owner/repo/report/old-run" \
  "$tmpdir/runner-cache/buildkit/old" \
  "$tmpdir/runner-cache/buildkit/web-frontend" \
  "$tmpdir/runner-cache/buildkit/current"
touch -t 202001010000 \
  "$tmpdir/runner-cache/artifacts/owner/repo/report/old-run" \
  "$tmpdir/runner-cache/buildkit/web-frontend"
bash build/scripts/ci/prune-ci-runner-cache.sh \
  --cache-root "$tmpdir/runner-cache" \
  --dry-run \
  --days 1 >"$tmpdir/prune.log"
grep -q '/artifacts/owner/repo/report/old-run' "$tmpdir/prune.log"
grep -q '/buildkit/web-frontend' "$tmpdir/prune.log"
! grep -q '/buildkit/old' "$tmpdir/prune.log"
! grep -q '/buildkit/current' "$tmpdir/prune.log"
bash build/scripts/ci/prune-ci-runner-cache.sh \
  --cache-root "$tmpdir/runner-cache" \
  --dry-run \
  --buildkit-all \
  --days 1 >"$tmpdir/prune-all.log"
grep -q '/buildkit/web-frontend' "$tmpdir/prune-all.log"
! grep -q '/buildkit/current' "$tmpdir/prune-all.log"
expect_failure unsafe-cache-root \
  bash build/scripts/ci/prune-ci-runner-cache.sh --cache-root /var/cache --apply

section "server-binaries artifact metadata and zero-compile resolution"
for script in \
  build/scripts/ci/build-container-image.sh \
  build/scripts/ci/build-server-binaries-docker.sh \
  build/scripts/ci/resolve-server-binaries.sh \
  build/scripts/ci/run-server-build-artifacts.sh; do
  grep -Fq "SOURCE_REVISION" "$script"
  grep -Fq "SERVER_VERSION" "$script"
  ! grep -Fq ".source-revision" "$script"
  ! grep -Fq ".server-version" "$script"
done
resolve_sha="0123456789abcdef0123456789abcdef01234567"
resolve_cache="$tmpdir/resolve-cache"
resolve_work="$tmpdir/resolve-work"
mkdir -p "$resolve_work"
cached_bins="$resolve_cache/artifacts/myoxus/myoxus/server-binaries/$resolve_sha"
mkdir -p "$cached_bins"
for bin in myoxus-server myoxus-cli myoxus-pdf-compiler; do
  printf '#!/bin/sh\necho %s\n' "$bin" >"$cached_bins/$bin"
  chmod 0755 "$cached_bins/$bin"
done
printf '%s\n' "$resolve_sha" >"$cached_bins/SOURCE_REVISION"
printf '1.2.3\n' >"$cached_bins/SERVER_VERSION"
bash build/scripts/ci/write-sha256sums.sh "$cached_bins"
(
  cd "$resolve_work"
  CI_RUNNER_CACHE="$resolve_cache" \
  GITHUB_REPOSITORY="myoxus/myoxus" \
  GITHUB_SHA="$resolve_sha" \
  EXPECTED_VERSION="1.2.3" \
  SERVER_BINARIES_DIR="dist/resolve-out" \
  ALLOW_COMPILE="false" \
    bash "$REPO_ROOT/build/scripts/ci/resolve-server-binaries.sh"
)
bash build/scripts/ci/verify-sha256sums.sh "$resolve_work/dist/resolve-out" >/dev/null
expect_failure missing-binaries-no-compile \
  bash -c 'cd "$1" && CI_RUNNER_CACHE="$2" GITHUB_REPOSITORY="myoxus/myoxus" GITHUB_SHA="fedcba9876543210fedcba9876543210fedcba98" EXPECTED_VERSION="1.2.3" SERVER_BINARIES_DIR="dist/resolve-miss" ALLOW_COMPILE="false" bash "$3/build/scripts/ci/resolve-server-binaries.sh"' \
    _ "$resolve_work" "$resolve_cache" "$REPO_ROOT"
expect_failure wrong-version-no-compile \
  bash -c 'cd "$1" && CI_RUNNER_CACHE="$2" GITHUB_REPOSITORY="myoxus/myoxus" GITHUB_SHA="$4" EXPECTED_VERSION="9.9.9" SERVER_BINARIES_DIR="dist/resolve-wrong-ver" ALLOW_COMPILE="false" bash "$3/build/scripts/ci/resolve-server-binaries.sh"' \
    _ "$resolve_work" "$resolve_cache" "$REPO_ROOT" "$resolve_sha"

section "auto-generated provenance inventories"
node --input-type=module <<'NODE'
import {execFileSync} from "node:child_process";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { refreshClientInventories } from "./build/scripts/release/refresh-source-inventories.mjs";
import { validateProvenance } from "./build/scripts/ci/verify-client-source-provenance.mjs";

const root = fs.mkdtempSync(path.join(os.tmpdir(), "myoxus-auto-prov-"));
try {
  const upstreamMit = fs.readFileSync("client/provenance/LICENSE-UPSTREAM-MIT.txt");
  const upstreamSha = createHash("sha256").update(upstreamMit).digest("hex");
  const write = (rel, content) => {
    const abs = path.join(root, rel);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, content);
  };
  write("client/provenance/LICENSE-UPSTREAM-MIT.txt", upstreamMit);
  write("client/libs/graphql/package.json", JSON.stringify({ name: "@myoxus/graphql", license: "AGPL-3.0-or-later" }) + "\n");
  const own = (marker,source) => marker+" SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors\n"+marker+" SPDX-License-Identifier: AGPL-3.0-or-later\n"+source;
  write("client/libs/graphql/src/new-query.gql", own("#","query AutoClassified { ok }\n"));
  write("client/apps/electron/src/new-helper.ts", "export const autoClassified = true;\n");
  const initialFiles = [
    "client/apps/electron/src/new-helper.ts",
    "client/libs/graphql/package.json",
    "client/libs/graphql/src/new-query.gql",
  ].sort();
  write("client/provenance/components.json", JSON.stringify({
    schemaVersion: 1,
    policy: {
      canonicalMyoxusCopyright: "2026-present Daniel Scharf and Myoxus contributors",
      upstreamCopyright: "2022-2026 TOEVERYTHING PTE. LTD. and its affiliates.",
      upstreamCutoff: { revision: "e31cca33540af2737dc9e520b70acac170c0709e", date: "2026-03-04" },
      upstreamMitLicense: {
        path: "client/provenance/LICENSE-UPSTREAM-MIT.txt",
        sha256: upstreamSha,
        originalCopyrightNotice: "2022-present TOEVERYTHING PTE. LTD. and its affiliates.",
      },
      scopedFiles: {
        roots: ["client/libs", "client/apps/electron"],
        pathCount: 0,
        pathSha256: "0".repeat(64),
      },
      bundledAssets: { extensions: ["png"], pathCount: 0, contentSha256: "0".repeat(64) },
      packageLicenses: {},
      reviewedMyoxusFiles: ["client/libs/graphql/package.json"],
      sourceLicensing: {
        unit: "file",
        retainedMitFileLicense: "MIT",
        newIndependentFileLicense: "AGPL-3.0-or-later",
      },
    },
    components: [
      {
        id: "client-shared-forkline",
        paths: ["client/libs/graphql/**"],
        origin: "F1/F2/M0",
        licenseExpression: "MIT AND AGPL-3.0-or-later",
        upstreamCutoff: { revision: "e31cca33540af2737dc9e520b70acac170c0709e", date: "2026-03-04" },
        copyrightNotices: [
          "2022-2026 TOEVERYTHING PTE. LTD. and its affiliates.",
          "2026-present Daniel Scharf and Myoxus contributors",
        ],
      },
      {
        id: "client-electron-myoxus",
        paths: ["client/apps/electron/src/existing.ts"],
        origin: "M0",
        licenseExpression: "AGPL-3.0-or-later",
        copyrightNotices: ["2026-present Daniel Scharf and Myoxus contributors"],
      },
    ],
  }, null, 2) + "\n");
  write("client/REUSE.toml", 'version = 1\n\n[[annotations]]\npath = []\nSPDX-FileCopyrightText = "2026-present Daniel Scharf and Myoxus contributors"\nSPDX-License-Identifier = "AGPL-3.0-or-later"\nX-Myoxus-Origin = "M0"\n');

  // Unknown paths stay unclassified until a declaration supplies ownership.
  assert.throws(() => refreshClientInventories(root), /Missing explicit Myoxus ownership/);
  write("client/apps/electron/src/new-helper.ts", own("//","export const autoClassified = true;\n"));
  refreshClientInventories(root);
  assert.deepEqual(validateProvenance(root), []);

  // Genuine third-party copyright or non-AGPL SPDX header must still fail closed.
  write("client/libs/graphql/src/third-party.ts", "// SPDX-License-Identifier: MIT\n// Copyright (c) 2024 Someone Else\nexport const x = 1;\n");
  assert.throws(() => refreshClientInventories(root), /Non-AGPL SPDX license needs explicit review/);
  fs.rmSync(path.join(root, "client/libs/graphql/src/third-party.ts"));

  // The same boundary applies to the editor. Its metadata has explicit path grants.
  const { refreshSourceInventories } = await import("./build/scripts/release/refresh-source-inventories.mjs");
  const { generateVirgultumProvenance } = await import("./build/scripts/ci/generate-virgultum-source-provenance.mjs");
  write("virgultum/provenance/LICENSE-MPL-2.0.txt", fs.readFileSync("virgultum/provenance/LICENSE-MPL-2.0.txt"));
  write("virgultum/scripts/vitest-global.js", "export {};\n");
  write("virgultum/tsconfig.json", "{}\n");
  write("virgultum/example/package.json", JSON.stringify({ name: "@virgultum/example", license: "AGPL-3.0-or-later" }) + "\n");
  write("virgultum/example/src/new-feature.ts", own("//","export const feature = 1;\n"));
  write("virgultum/provenance/sources.json", JSON.stringify({
    schemaVersion: 1,
    policy: { newMyoxusLicense: "AGPL-3.0-or-later", retainedMitFileLicense: "MIT" },
    annotations: [
      {
        origin: "M0",
        licenseExpression: "AGPL-3.0-or-later",
        copyrightNotices: ["2026-present Daniel Scharf and Myoxus contributors"],
        files: ["virgultum/scripts/vitest-global.js", "virgultum/tsconfig.json", "virgultum/example/package.json"].map(path => ({path})),
      },
    ],
  }, null, 2) + "\n");
  await refreshSourceInventories(root);
  const virgultumReport = generateVirgultumProvenance(root);
  assert.equal(virgultumReport.generatedFrom.trackedPathCount, 4);
  assert.equal(virgultumReport.packages[0].origin, "M0");
  // Check the candidate tree. A stale staged edit remains invalid even if
  // the developer has already restored the working copy.
  const gate = path.resolve("build/scripts/ci/check-source-inventories.mjs");
  const env = Object.fromEntries(Object.entries(process.env).filter(([key]) => !key.startsWith("GIT_")));
  const run = (command, ...args) => execFileSync(command, args, {cwd: root, env, stdio: "pipe"});
  run("git", "init", "-q");
  run("git", "config", "core.autocrlf", "false");
  run("git", "add", "-f", ".");
  run(process.execPath, gate, "--staged");
  const source = "virgultum/example/src/new-feature.ts";
  const original = fs.readFileSync(path.join(root, source));
  write(source, "export const change = 1;\n");
  run("git", "add", source);
  write(source, original);
  assert.throws(() => run(process.execPath, gate, "--staged"), /source changed/);
  run("git", "add", source);
  run("git", "rm", "--cached", "-f", "client/libs/graphql/src/new-query.gql");
  assert.throws(() => run(process.execPath, gate, "--staged"), /stale REUSE annotation/);
  fs.rmSync(path.join(root, ".git"), {recursive: true, force: true});

  // Third-party copyright inside virgultum still fails closed.
  write("virgultum/example/src/foreign.ts", "// Copyright (c) 2024 Foreign Author\nexport const x = 2;\n");
  await assert.rejects(() => refreshSourceInventories(root), /Third-party copyright line needs explicit review/);
} finally {
  fs.rmSync(root, { recursive: true, force: true });
}
NODE

node --test build/scripts/ci/test-macos-build-only.mjs build/scripts/ci/test-macos-bundle-closure.mjs
node --test build/scripts/ci/test-macos-client-release.mjs
echo "CI helper fixture tests passed."
