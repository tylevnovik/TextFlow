$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
$cacheRoot = Join-Path $projectRoot ".bun-cache"
$tempRoot = Join-Path $projectRoot ".tmp\bun"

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

  throw "Missing Bun. Install Bun or set TEXTFLOW_BUN to bun.exe, then rerun .\scripts\bootstrap-frontend.ps1."
}

New-Item -ItemType Directory -Path $cacheRoot -Force | Out-Null
New-Item -ItemType Directory -Path $tempRoot -Force | Out-Null

$env:BUN_INSTALL_CACHE_DIR = $cacheRoot
$env:TEMP = $tempRoot
$env:TMP = $tempRoot

$bunExe = Resolve-Bun
Push-Location $projectRoot
try {
  & $bunExe install
  if ($LASTEXITCODE -ne 0) {
    throw "bun install failed."
  }
}
finally {
  Pop-Location
}

Write-Host "Frontend dependencies installed with Bun at $cacheRoot"
