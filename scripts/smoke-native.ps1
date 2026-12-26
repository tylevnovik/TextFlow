param(
    [string]$ApplicationRoot = '',
    [switch]$ReleaseCapture,
    [switch]$RoutesOnly,
    [switch]$ExtensionsOnly,
    [switch]$ModelsOnly,
    [switch]$PickersOnly,
    [switch]$ModalsOnly,
    [switch]$SemanticOnly
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$smoke = Join-Path ([IO.Path]::GetTempPath()) ('tf-replay-' + [guid]::NewGuid().ToString('N').Substring(0,12))
$frames = Join-Path $smoke 'frames'
$workspace = Join-Path $smoke 'workspace'
$null = New-Item -ItemType Directory -Path $smoke
$previous = @{}
foreach ($key in @('PATH','TEMP','TMP','TEXTFLOW_WORKSPACE_ROOT','TEXTFLOW_NATIVE_RESOURCES',
    'TEXTFLOW_TEST_WASM','TEXTFLOW_MODEL_DIR','TEXTFLOW_INFER_BIN')) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key)
}
Write-Host "Replay working directory: $smoke"
Push-Location $root
try {
    $env:TEXTFLOW_WORKSPACE_ROOT = $workspace
    $env:TEXTFLOW_MODEL_DIR = $null
    $env:TEXTFLOW_INFER_BIN = $null
    $env:TEXTFLOW_NATIVE_RESOURCES = $null
    $build = @('build','--locked','-p','textflow-studio','--features','capture')
    $profile = 'debug'
    if ($ReleaseCapture) { $profile = 'release'; $build += '--release' }
    if (-not $ApplicationRoot) {
        $build += @('-p','textflow-infer')
        & (Join-Path $PSScriptRoot 'prepare-native.ps1')
    }
    if (-not ($RoutesOnly -or $PickersOnly -or $ModalsOnly)) { & (Join-Path $PSScriptRoot 'prepare-test-plugin.ps1') -ApplicationRoot $ApplicationRoot }
    & cargo @build
    if ($LASTEXITCODE -ne 0) { throw 'Replay build failed.' }
    $buildRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    if (-not [IO.Path]::IsPathRooted($buildRoot)) { $buildRoot = Join-Path $root $buildRoot }
    $program = Join-Path $buildRoot "$profile\textflow-studio.exe"
    if ($ApplicationRoot) {
        $package = (Resolve-Path -LiteralPath $ApplicationRoot).Path
        $env:TEXTFLOW_INFER_BIN = (Resolve-Path -LiteralPath (Join-Path $package 'textflow-infer.exe')).Path
        $assets = (Resolve-Path -LiteralPath (Join-Path $package 'resources')).Path
        if (-not (Test-Path -LiteralPath (Join-Path $assets 'native-catalog.json') -PathType Leaf)) { throw 'Missing packaged catalog.' }
        Copy-Item -LiteralPath $assets -Destination (Join-Path $smoke 'resources') -Recurse
        Copy-Item -LiteralPath $program -Destination (Join-Path $smoke 'replay.exe')
        $program = Join-Path $smoke 'replay.exe'
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    }
    $scenario = if ($ModalsOnly) { '--modals' } elseif ($PickersOnly) { '--pickers' } elseif ($RoutesOnly) { '--branches' } elseif ($ExtensionsOnly) { '--extensions' } elseif ($ModelsOnly) { '--models' } elseif ($SemanticOnly) { '--semantic' } else { '--exercise' }
    $run = Start-Process -FilePath $program -WorkingDirectory $smoke -WindowStyle Hidden -PassThru -Wait -ArgumentList @(
        '--verify', ('"' + $frames + '"'), $scenario
    ) -RedirectStandardOutput (Join-Path $smoke 'replay.log') -RedirectStandardError (Join-Path $smoke 'replay.err')
    if (($run.ExitCode -ne 0) -or -not (Test-Path -LiteralPath (Join-Path $frames 'verified.txt'))) {
        Get-Content -LiteralPath (Join-Path $smoke 'replay.err') -Tail 35 -Encoding UTF8
        throw "The GPUI interaction replay failed ($($run.ExitCode)). Inspect $smoke."
    }
    if ($ExtensionsOnly) { Write-Host "GPUI extensions passed. Screenshots: $frames"; return }
    if ($ModelsOnly -or $SemanticOnly -or $PickersOnly -or $ModalsOnly) { Write-Host "GPUI $scenario passed. Screenshots: $frames"; return }
    if ($RoutesOnly) {
        # The last operation of --branches runs the second preprocessing path.
        $request = Get-ChildItem -LiteralPath (Join-Path $workspace 'projects') -File -Filter request.json.gz -Recurse |
            Sort-Object -Property LastWriteTimeUtc -Descending | Select-Object -First 1
        if (-not $request) { throw 'No archived route request was created.' }
        $fixture = Join-Path $smoke 'routes.json.gz'
        Copy-Item -LiteralPath $request.FullName -Destination $fixture
        Write-Host "GPUI branch replay passed. Screenshots: $frames"
        Write-Host "Route request: $fixture"
        return
    }
    $env:PATH = $previous['PATH']
    & (Join-Path $PSScriptRoot 'test-native-workflows.ps1') -ApplicationRoot $ApplicationRoot -ReleaseTests:$ReleaseCapture
    if ($ApplicationRoot) { $env:TEXTFLOW_NATIVE_RESOURCES = $assets }
    & cargo run --locked -p textflow-core --example verify_projection -- --with-replay
    if ($LASTEXITCODE -ne 0) { throw 'Typed project projection differs from its JSON export.' }
    Write-Host "GPUI and engine checks passed. Screenshots: $frames"
}
finally {
    foreach ($key in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
    }
    Pop-Location
}
