# SPDX-License-Identifier: AGPL-3.0-or-later
$ErrorActionPreference = "Stop"
$artifactToken = $env:ARTIFACT_TOKEN
Remove-Item Env:ARTIFACT_TOKEN -ErrorAction SilentlyContinue
. ./build/scripts/ci/verify-windows-electron-toolchain.ps1
yarn install --immutable
if ($LASTEXITCODE -ne 0) { throw "Yarn install failed" }
yarn playwright install chromium
if ($LASTEXITCODE -ne 0) { throw "Chromium install failed" }
$downloadRoot = $null
try {
  if ($env:ARTIFACT_RUN) {
    $prefix = Join-Path $env:RUNNER_TEMP "update-windows"
    $env:ARTIFACT_TOKEN = $artifactToken
    $download = node build/scripts/ci/fetch-electron-update-fixture.mjs $env:ARTIFACT_RUN $env:ARTIFACT_REVISION "electron-update-windows-$env:MYOXUS_UPDATE_E2E_BACKEND-$env:MYOXUS_UPDATE_E2E_CHANNEL" $prefix
    if ($LASTEXITCODE -ne 0) { throw "Retained Windows fixture verification failed" }
    if (-not ($download -is [string]) -or -not $download.StartsWith("$prefix-")) { throw "Invalid fixture directory" }
    $downloadRoot = $download
    $env:MYOXUS_UPDATE_E2E_REUSE_DIR = Join-Path $downloadRoot "payload"
  }
  # Repository credentials must not enter the tested application.
  Remove-Item Env:ARTIFACT_TOKEN -ErrorAction SilentlyContinue
  bash build/scripts/test/run.sh --suite desktop.electron.update-e2e --include-manual --strict
  if ($LASTEXITCODE -ne 0) { throw "Native update check failed" }
}
finally {
  Remove-Item Env:ARTIFACT_TOKEN -ErrorAction SilentlyContinue
  if ($downloadRoot -and (Test-Path -LiteralPath $downloadRoot)) { Remove-Item -LiteralPath $downloadRoot -Recurse -Force }
}
