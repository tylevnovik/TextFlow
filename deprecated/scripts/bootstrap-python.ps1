param(
  [string]$Python = "",
  [switch]$Locked
)

$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
$engineRoot = Join-Path $projectRoot "services\python-engine"
$venvPath = Join-Path $engineRoot ".venv"
$pythonExe = Join-Path $venvPath "Scripts\python.exe"
$pythonVersionFile = Join-Path $engineRoot ".python-version"
$tempRoot = Join-Path $engineRoot ".tmp"
$uvCacheRoot = Join-Path $engineRoot ".uv-cache"

$uv = Get-Command uv -ErrorAction SilentlyContinue
if (-not $uv) {
  throw "Missing uv. Install uv first, then rerun .\scripts\bootstrap-python.ps1."
}

if (-not $Python -and (Test-Path $pythonVersionFile)) {
  $Python = (Get-Content -LiteralPath $pythonVersionFile -Raw).Trim()
}

New-Item -ItemType Directory -Path $tempRoot -Force | Out-Null
New-Item -ItemType Directory -Path $uvCacheRoot -Force | Out-Null
$env:TEMP = $tempRoot
$env:TMP = $tempRoot
if (-not $env:UV_CACHE_DIR) {
  $env:UV_CACHE_DIR = $uvCacheRoot
}

$syncArgs = @("sync", "--all-extras")
if ($Locked) {
  $syncArgs += "--locked"
}
if ($Python) {
  $syncArgs += @("--python", $Python)
}

Push-Location $engineRoot
try {
  & $uv.Source @syncArgs
  if ($LASTEXITCODE -ne 0) {
    throw "uv sync failed."
  }
}
finally {
  Pop-Location
}

if (-not (Test-Path $pythonExe)) {
  throw "uv sync finished but did not create $pythonExe"
}

& $pythonExe --version
Write-Host "Python venv is ready at $venvPath"
