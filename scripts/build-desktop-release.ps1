[CmdletBinding()]
param(
    [switch]$Installer,
    [switch]$StandaloneCompute,
    [string]$MakeNSIS = ''
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$buildRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
if (-not [IO.Path]::IsPathRooted($buildRoot)) { $buildRoot = Join-Path $root $buildRoot }
$work = Join-Path $buildRoot ('native-stage-' + [guid]::NewGuid().ToString('N').Substring(0, 10))
$oldWasm = $env:TEXTFLOW_TEST_WASM
Push-Location $root
try {
    $options = @()
    $editions = @('studio')
    if ($MakeNSIS -and -not $Installer) { throw 'Specify -Installer to use -MakeNSIS.' }
    if ($Installer -and -not $MakeNSIS) {
        $command = Get-Command makensis.exe -ErrorAction SilentlyContinue
        $candidates = @($command.Source,
            ([IO.Path]::Combine([Environment]::GetFolderPath('ProgramFilesX86'), 'NSIS', 'makensis.exe')),
            "$env:LOCALAPPDATA\Programs\NSIS\makensis.exe")
        $MakeNSIS = $candidates | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
    }
    if ($Installer) {
        if (-not $MakeNSIS) { throw 'NSIS 3 is required. Install it or specify -MakeNSIS path\to\makensis.exe.' }
        $options += @('--installer', (Resolve-Path -LiteralPath $MakeNSIS).Path)
    }
    if ($StandaloneCompute) {
        $editions += 'compute'
        $options += '--standalone-compute'
    }
    $null = New-Item -ItemType Directory -Path $work
    & (Join-Path $PSScriptRoot 'build-native-binaries.ps1')
    $binaries = Join-Path $buildRoot 'x86_64-pc-windows-msvc\release'
    foreach ($kind in $editions) {
        & cargo run --locked --manifest-path tools/native-notices/Cargo.toml -- --root $root --edition $kind --output (Join-Path $work "$kind.txt")
        if ($LASTEXITCODE -ne 0) { throw "Third-party notices failed for $kind." }
    }
    & cargo run --locked --release -p textflow-dist -- package $work $binaries $env:TEXTFLOW_TEST_WASM @options
    if ($LASTEXITCODE -ne 0) { throw 'Native packaging failed.' }
    Write-Host "Staged application: $work\studio"
}
finally {
    $env:TEXTFLOW_TEST_WASM = $oldWasm
    Pop-Location
}
