param([string]$ApplicationRoot = '', [switch]$ReleaseTests)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previous = @{}
foreach ($key in @('TEXTFLOW_WORKSPACE_ROOT','TEXTFLOW_NATIVE_RESOURCES','TEXTFLOW_TEST_WASM',
                  'TEXTFLOW_INFER_BIN','TEXTFLOW_MODEL_DIR')) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location $root
try {
    $env:TEXTFLOW_WORKSPACE_ROOT = $null
    $env:TEXTFLOW_MODEL_DIR = $null
    $env:TEXTFLOW_INFER_BIN = $null
    if ($ApplicationRoot) {
        $package = (Resolve-Path -LiteralPath $ApplicationRoot).Path
        $env:TEXTFLOW_NATIVE_RESOURCES = (Resolve-Path -LiteralPath (Join-Path $package 'resources')).Path
        if (-not (Test-Path -LiteralPath (Join-Path $env:TEXTFLOW_NATIVE_RESOURCES 'native-catalog.json') -PathType Leaf)) {
            throw 'Application package is missing the native catalog.'
        }
    } else {
        & (Join-Path $PSScriptRoot 'prepare-native.ps1')
    }
    & (Join-Path $PSScriptRoot 'prepare-test-plugin.ps1') -ApplicationRoot $ApplicationRoot
    if ($env:TEXTFLOW_TEST_MODEL_SOURCE) {
        if ($ApplicationRoot) {
            $env:TEXTFLOW_INFER_BIN = (Resolve-Path -LiteralPath (Join-Path $package 'textflow-infer.exe')).Path
        } else {
            $worker = @('build','--locked','-p','textflow-infer')
            $profile = 'debug'
            if ($ReleaseTests) { $worker += '--release'; $profile = 'release' }
            & cargo @worker
            if ($LASTEXITCODE -ne 0) { throw 'Local inference worker compilation failed.' }
            $base = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
            $env:TEXTFLOW_INFER_BIN = (Resolve-Path -LiteralPath (Join-Path $base "$profile\textflow-infer.exe")).Path
        }
    }
    $arguments = @('test','--locked','-p','textflow-core','--test','standalone','--test','native_samples','--test','migration','--test','wasm_plugins','--test','semantic_workflow','--test','keyword_workflow')
    if ($ReleaseTests) { $arguments += '--release' }
    & cargo @arguments -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Native project and workflow tests failed.' }
}
finally {
    foreach ($key in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
    }
    Pop-Location
}
