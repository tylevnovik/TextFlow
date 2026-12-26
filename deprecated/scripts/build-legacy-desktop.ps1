param(
  [Nullable[int]]$RowLimit = $null,
  [string]$WosSeed = "",
  [string]$IncopatSeed = "",
  [string]$ScopusSeed = "",
  [switch]$AllowRestrictedSampleData
)

$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
$desktopRoot = Join-Path $projectRoot "apps\desktop"

function Resolve-Bun {
  if ($env:TEXTFLOW_BUN -and (Test-Path -LiteralPath $env:TEXTFLOW_BUN)) {
    return $env:TEXTFLOW_BUN
  }

  $bun = Get-Command bun -ErrorAction SilentlyContinue
  if ($bun) {
    return $bun.Source
  }

  $candidates = @(
    (Join-Path $env:USERPROFILE ".bun\bin\bun.exe"),
    (Join-Path $env:LOCALAPPDATA "Programs\Bun\bun.exe"),
    (Join-Path $env:APPDATA "npm\bun.cmd"),
    (Join-Path $env:LOCALAPPDATA "Microsoft\WinGet\Links\bun.exe")
  )
  foreach ($candidate in $candidates) {
    if (Test-Path -LiteralPath $candidate) {
      return $candidate
    }
  }

  throw "Missing Bun. Install Bun or set TEXTFLOW_BUN to bun.exe before building."
}

$bunExe = Resolve-Bun

Push-Location $projectRoot
try {
  & $bunExe run config:check
  if ($LASTEXITCODE -ne 0) {
    throw "Desktop release build stopped because project config is out of sync."
  }

  $sidecarArgs = @{}
  if ($null -ne $RowLimit) {
    $sidecarArgs.RowLimit = $RowLimit
  }
  if ($WosSeed) {
    $sidecarArgs.WosSeed = $WosSeed
  }
  if ($IncopatSeed) {
    $sidecarArgs.IncopatSeed = $IncopatSeed
  }
  if ($ScopusSeed) {
    $sidecarArgs.ScopusSeed = $ScopusSeed
  }
  if ($AllowRestrictedSampleData) {
    $sidecarArgs.AllowRestrictedSampleData = $true
  }

  & (Join-Path $PSScriptRoot "build-python-sidecar.ps1") @sidecarArgs
  if ($LASTEXITCODE -ne 0) {
    throw "Desktop release build stopped because Python sidecar build failed."
  }

  Push-Location $desktopRoot
  try {
    & $bunExe run build
    if ($LASTEXITCODE -ne 0) {
      throw "Desktop release build stopped because frontend build failed."
    }
  }
  finally {
    Pop-Location
  }
}
finally {
  Pop-Location
}
