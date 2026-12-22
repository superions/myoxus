# SPDX-License-Identifier: AGPL-3.0-or-later

$ErrorActionPreference = "Stop"

if ($env:OS -ne "Windows_NT") {
  throw "Windows runner required"
}

$nodeVersion = "26.15.1"
$nodeArchiveSha256 =
  "d2547f11d5f9b9d227c73ae32ce7c47ea9acfdf1fe77421268909c5e0c37de1e"
$corepackVersion = "0.36.0"
$myoxusTools = Join-Path $env:LOCALAPPDATA "Myoxus"
$nodeRoot = Join-Path $myoxusTools "Node"
$nodeCurrent = Join-Path $nodeRoot "current"
# Parallel matrix jobs share the Windows account. npm supplies all shims, so
# keep them and the activated Yarn version inside this job's temporary root.
$nodeTools = Join-Path $env:RUNNER_TEMP ("corepack-" + [IO.Path]::GetRandomFileName())
$corepackHome = Join-Path $nodeTools "cache"
$nodeExecutable = Join-Path $nodeCurrent "node.exe"
$npmExecutable = Join-Path $nodeCurrent "npm.cmd"
$corepackExecutable = Join-Path $nodeTools "corepack.cmd"

$currentNodeVersion = if (Test-Path -LiteralPath $nodeExecutable -PathType Leaf) {
  (& $nodeExecutable --version).Trim()
}
else {
  "missing"
}
if ($currentNodeVersion -ne "v$nodeVersion") {
  $temporaryRoot = $nodeTools
  New-Item -ItemType Directory -Force -Path $temporaryRoot | Out-Null
  $archive = Join-Path $temporaryRoot "node-v$nodeVersion-win-x64.zip"
  $extractRoot = Join-Path $temporaryRoot "myoxus-node-$nodeVersion"
  # Never replace the account-wide runtime beneath another active build, and
  # never place a directory named `node` next to npm's POSIX `yarn` shim under
  # $nodeTools: Git Bash evaluates `[ -x "$basedir/node" ]` as true for a
  # directory and fails with exit 126 when invoking `yarn` (e.g. SBOM step).
  $nodeCurrent = Join-Path $temporaryRoot "node-runtime"
  $nodeExecutable = Join-Path $nodeCurrent "node.exe"
  $npmExecutable = Join-Path $nodeCurrent "npm.cmd"
  $previousProgressPreference = $ProgressPreference
  try {
    $ProgressPreference = "SilentlyContinue"
    Invoke-WebRequest `
      -UseBasicParsing `
      -Uri "https://nodejs.org/dist/v$nodeVersion/node-v$nodeVersion-win-x64.zip" `
      -OutFile $archive
    $actualSha256 = (
      Get-FileHash -LiteralPath $archive -Algorithm SHA256
    ).Hash.ToLowerInvariant()
    if ($actualSha256 -ne $nodeArchiveSha256) {
      throw "Pinned Node archive SHA-256 mismatch"
    }
    if (Test-Path -LiteralPath $extractRoot) {
      Remove-Item -LiteralPath $extractRoot -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path $extractRoot | Out-Null
    Expand-Archive -LiteralPath $archive -DestinationPath $extractRoot -Force
    Move-Item `
      -LiteralPath (Join-Path $extractRoot "node-v$nodeVersion-win-x64") `
      -Destination $nodeCurrent
  }
  finally {
    $ProgressPreference = $previousProgressPreference
    Remove-Item -LiteralPath $archive -Force -ErrorAction SilentlyContinue
    Remove-Item `
      -LiteralPath $extractRoot `
      -Recurse `
      -Force `
      -ErrorAction SilentlyContinue
  }
}

# Windows PowerShell treats the distinct "Myoxus" and "myoxus" script keys
# as duplicates in ConvertFrom-Json. Read the manifest with the verified Node.
$packageManager = & $nodeExecutable -p "require('./package.json').packageManager"
if ($LASTEXITCODE -ne 0 -or $packageManager -notmatch '^yarn@(\d+\.\d+\.\d+)$') {
  throw "Expected an exact Yarn pin in package.json"
}
$yarnVersion = $Matches[1]
New-Item -ItemType Directory -Force -Path $nodeTools,$corepackHome | Out-Null
$env:Path = "$nodeTools;$nodeCurrent;$env:Path"
& $nodeExecutable build/scripts/ci/verify-electron-updater-source.mjs --prepare
if ($LASTEXITCODE -ne 0) { throw "Reviewed updater snapshot preparation failed" }
$env:COREPACK_HOME = $corepackHome
& $npmExecutable install --global --prefix $nodeTools "corepack@$corepackVersion"
if ($LASTEXITCODE -ne 0) {
  throw "Corepack $corepackVersion installation failed"
}
if (-not (Test-Path -LiteralPath (Join-Path $nodeTools "yarn.cmd") -PathType Leaf)) {
  throw "Missing job-local Yarn shim"
}
& $corepackExecutable prepare $packageManager --activate
if ($LASTEXITCODE -ne 0) {
  throw "Yarn $yarnVersion activation failed"
}

$cargoHome = if ([string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
  Join-Path $env:USERPROFILE ".cargo"
}
else {
  $env:CARGO_HOME
}
$cargoBin = Join-Path $cargoHome "bin"
$cargoExecutable = Join-Path $cargoBin "cargo.exe"

$env:CARGO_HOME = $cargoHome
if (-not (Get-Command cargo.exe -ErrorAction SilentlyContinue) -and
    (Test-Path -LiteralPath $cargoExecutable -PathType Leaf)) {
  $env:Path = "$cargoBin;$env:Path"
}

if (-not (Get-Command rustup.exe -ErrorAction SilentlyContinue)) {
  $rustupVersion = "1.29.0"
  $rustupSha256 =
    "86478e53f769379d7f0ebfa7c9aa97cb76ca92233f79aa2cc0dbee2efaac73c7"
  $temporaryRoot = $nodeTools
  New-Item -ItemType Directory -Force -Path $temporaryRoot | Out-Null
  $rustupInit = Join-Path $temporaryRoot "rustup-init-$rustupVersion.exe"
  $rustupUrl =
    "https://static.rust-lang.org/rustup/archive/$rustupVersion/x86_64-pc-windows-msvc/rustup-init.exe"
  $previousProgressPreference = $ProgressPreference
  try {
    $ProgressPreference = "SilentlyContinue"
    Invoke-WebRequest -UseBasicParsing -Uri $rustupUrl -OutFile $rustupInit
    $actualSha256 = (
      Get-FileHash -LiteralPath $rustupInit -Algorithm SHA256
    ).Hash.ToLowerInvariant()
    if ($actualSha256 -ne $rustupSha256) {
      throw "Pinned rustup-init SHA-256 mismatch"
    }
    & $rustupInit -y --no-modify-path --profile minimal --default-toolchain none
    if ($LASTEXITCODE -ne 0) {
      throw "User-local rustup installation failed"
    }
  }
  finally {
    $ProgressPreference = $previousProgressPreference
    Remove-Item -LiteralPath $rustupInit -Force -ErrorAction SilentlyContinue
  }
  $env:Path = "$cargoBin;$env:Path"
}

foreach ($command in @("node", "yarn", "rustup", "rustc", "cargo")) {
  if (-not (Get-Command $command -ErrorAction SilentlyContinue)) {
    throw "$command is required on the Windows Electron runner"
  }
}

$nodeMajor = (node -p "process.versions.node.split('.')[0]").Trim()
$activeYarnVersion = (yarn --version).Trim()
if ($nodeMajor -ne "26") {
  throw "Node 26 is required, found $nodeMajor"
}
if ($activeYarnVersion -ne $yarnVersion) {
  throw "Yarn $yarnVersion is required, found $activeYarnVersion"
}

if (-not (rustup toolchain list | Where-Object { $_ -match '^stable(-| )' })) {
  rustup toolchain install stable --profile minimal
  if ($LASTEXITCODE -ne 0) { throw "Failed to install the stable Rust toolchain" }
}
$env:RUSTUP_TOOLCHAIN = "stable"
if ($env:GITHUB_PATH -and $env:GITHUB_ENV) {
  $utf8 = New-Object Text.UTF8Encoding($false)
  [IO.File]::AppendAllText($env:GITHUB_PATH, "$cargoBin`n$nodeCurrent`n$nodeTools`n", $utf8)
  [IO.File]::AppendAllText($env:GITHUB_ENV, "COREPACK_HOME=$corepackHome`nRUSTUP_TOOLCHAIN=stable`n", $utf8)
}

$rustVersionLine = rustc -Vv
if ($LASTEXITCODE -ne 0) {
  throw "Failed to read the active Rust compiler version"
}
$rustRelease = ($rustVersionLine | Where-Object { $_ -like "release:*" } | Select-Object -First 1) -replace "^release:\s*", ""
if ([string]::IsNullOrWhiteSpace($rustRelease)) {
  throw "Unable to determine the active Rust compiler release"
}

cargo metadata `
  --format-version 1 `
  --no-deps `
  --manifest-path client/libs/local-store/Cargo.toml |
  Out-Null
if ($LASTEXITCODE -ne 0) {
  throw "Windows Electron Cargo metadata failed"
}

Write-Host "Windows Electron toolchain: Node $nodeVersion, Yarn $yarnVersion, Rust stable ($rustRelease)"
