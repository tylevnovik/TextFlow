param([string]$EnginePath = '', [string]$MakeNSIS = '', [switch]$RustOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$python = Join-Path $root 'services\python-engine\.venv\Scripts\python.exe'
$buildRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if (-not [IO.Path]::IsPathRooted($buildRoot)) { $buildRoot = Join-Path $root $buildRoot }
$work = Join-Path $buildRoot ('native-stage-' + [guid]::NewGuid().ToString('N').Substring(0, 10))
$null = New-Item -ItemType Directory -Path $work
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
$oldEncoding = $env:PYTHONUTF8
$oldCatalog = $env:TEXTFLOW_NATIVE_CATALOG
$oldWorkspace = $env:TEXTFLOW_BUNDLED_SAMPLE_WORKSPACE_ROOT
Push-Location $root
try {
    if (-not $MakeNSIS) {
        $command = Get-Command makensis.exe -ErrorAction SilentlyContinue
        $candidates = @($command.Source, "$env:LOCALAPPDATA\tauri\NSIS\makensis.exe",
            ([IO.Path]::Combine([Environment]::GetFolderPath('ProgramFilesX86'), 'NSIS', 'makensis.exe')))
        $MakeNSIS = $candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
    }
    if (-not $MakeNSIS) { throw 'NSIS 3 is required. Install it or pass -MakeNSIS C:\path\to\makensis.exe.' }
    $env:PYTHONUTF8 = '1'
    & (Join-Path $PSScriptRoot 'build-native-binaries.ps1')
    if ($RustOnly) {
        if ($EnginePath) { throw "Do not combine -RustOnly and -EnginePath." }
        & (Join-Path $PSScriptRoot 'prepare-native.ps1') -SkipKernels
    }
    elseif (-not $EnginePath) {
        $EnginePath = Join-Path $work 'engine'
        & (Join-Path $PSScriptRoot 'build-python-sidecar.ps1') -Native -OutputRoot $EnginePath
    }
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
    $resources = if ($RustOnly) {
        @('--catalog', $env:TEXTFLOW_NATIVE_CATALOG, '--sample', $env:TEXTFLOW_BUNDLED_SAMPLE_WORKSPACE_ROOT)
    } else { @('--engine', $EnginePath) }
    & $python scripts/native_release.py --work $work --makensis $MakeNSIS @resources
    if ($LASTEXITCODE -ne 0) { throw 'Native packaging failed.' }
    Write-Host "Staged application: $work\studio"
    if (-not $RustOnly) { Write-Host "Staged compatibility edition: $work\studio-compat" }
}
finally {
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
    $env:PYTHONUTF8 = $oldEncoding
    $env:TEXTFLOW_NATIVE_CATALOG = $oldCatalog
    $env:TEXTFLOW_BUNDLED_SAMPLE_WORKSPACE_ROOT = $oldWorkspace
    Pop-Location
}
