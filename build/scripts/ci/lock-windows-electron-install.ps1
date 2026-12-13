# SPDX-License-Identifier: AGPL-3.0-or-later
param(
  [Parameter(Mandatory = $true)][ValidateSet('stable', 'beta', 'internal')][string]$Channel,
  [switch]$HoldUntilEof
)
$ErrorActionPreference = 'Stop'
# Registry, shortcuts and uninstaller share one channel identity across jobs.
# An abandoned mutex still requires the caller's full registration preflight.
$mutex = [Threading.Mutex]::new($false, "Global\Myoxus-Electron-Install-$Channel")
try {
  try { $locked = $mutex.WaitOne([TimeSpan]::FromMinutes(15)) }
  catch [Threading.AbandonedMutexException] { $locked = $true }
  if (-not $locked) { throw "Timed out waiting for $Channel installer ownership" }
} catch {
  $mutex.Dispose()
  throw
}
if (-not $HoldUntilEof) { return $mutex }
try {
  [Console]::WriteLine('locked')
  [Console]::Out.Flush()
  [void][Console]::In.ReadToEnd()
} finally {
  $mutex.ReleaseMutex()
  $mutex.Dispose()
}
