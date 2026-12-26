param(
  [ValidateSet("fast", "full")]
  [string]$Suite = "fast",
  [string[]]$AdditionalPytestArgs = @()
)

$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
$engineRoot = Join-Path $projectRoot "services\python-engine"
$pythonExe = Join-Path $engineRoot ".venv\Scripts\python.exe"
$tempRoot = if ($env:TEXTFLOW_BUILD_TEMP) {
  Join-Path ([IO.Path]::GetFullPath($env:TEXTFLOW_BUILD_TEMP)) "pytest-work"
} else {
  Join-Path $engineRoot ".tmp"
}
$pytestTemp = Join-Path $tempRoot "pytest"
$pytestCache = Join-Path $tempRoot "pytest-cache"

function Test-EnginePython {
  if (-not (Test-Path $pythonExe)) {
    return $false
  }
  & $pythonExe --version *> $null
  return $LASTEXITCODE -eq 0
}

if (-not (Test-EnginePython)) {
  & (Join-Path $PSScriptRoot "bootstrap-python.ps1")
  if ($LASTEXITCODE -ne 0 -or -not (Test-EnginePython)) {
    throw "Python engine .venv is not usable. Bootstrap failed."
  }
}

New-Item -ItemType Directory -Path $pytestTemp -Force | Out-Null
New-Item -ItemType Directory -Path $pytestCache -Force | Out-Null
$env:TEMP = $tempRoot
$env:TMP = $tempRoot

Push-Location $engineRoot
try {
  $pytestArgs = @("-m", "pytest", "tests", "-q")
  if ($Suite -eq "fast") {
    $pytestArgs += @("-m", "not engine_full")
  }
  if ($AdditionalPytestArgs.Count -gt 0) {
    $pytestArgs += $AdditionalPytestArgs
  }
  & $pythonExe @pytestArgs
  if ($LASTEXITCODE -ne 0) {
    throw "Engine tests failed with exit code $LASTEXITCODE."
  }
}
finally {
  Pop-Location
}
