param([string]$ApplicationRoot = '', [switch]$ReleaseTests, [switch]$UsePrepared)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previous = @{}
foreach ($key in @('TEXTFLOW_WORKSPACE_ROOT','TEXTFLOW_NODE_PLUGIN_DIR','TEXTFLOW_NATIVE_CATALOG',
    'TEXTFLOW_BUNDLED_SAMPLE_WORKSPACE_ROOT','TEXTFLOW_EXECUTION_MODE','TEXTFLOW_STORAGE_READER','PYTHONUTF8',
    'TEXTFLOW_TEST_ENGINE','TEXTFLOW_TEST_WASM','TEXTFLOW_NATIVE_ONLY','TEXTFLOW_INFER_BIN','TEXTFLOW_MODEL_DIR')) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location $root
try {
    $env:TEXTFLOW_TEST_ENGINE = $null
    $env:TEXTFLOW_NODE_PLUGIN_DIR = $null
    $env:TEXTFLOW_NATIVE_ONLY = '1'
    $env:TEXTFLOW_MODEL_DIR = $null
    $env:TEXTFLOW_INFER_BIN = $null
    $env:TEXTFLOW_STORAGE_READER = $null
    if ($ApplicationRoot) {
        $package = (Resolve-Path -LiteralPath $ApplicationRoot).Path
        $resources = Join-Path $package 'resources'
        $env:TEXTFLOW_NATIVE_CATALOG = $null
        $env:TEXTFLOW_BUNDLED_SAMPLE_WORKSPACE_ROOT = $null
        $env:TEXTFLOW_TEST_ENGINE = if (Test-Path -LiteralPath (Join-Path $resources 'native-catalog.json') -PathType Leaf) {
            $resources
        } else {
            $path = Join-Path $package 'engine'
            if (-not (Test-Path -LiteralPath (Join-Path $path '_internal\app\native-catalog.json') -PathType Leaf)) {
                throw 'Application package has neither a compact nor a full resource catalog.'
            }
            $path
        }
    } elseif (-not $UsePrepared) {
        & (Join-Path $PSScriptRoot 'prepare-native.ps1') -SkipKernels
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
    $arguments = @('test','--locked','-p','textflow-core','--test','standalone','--test','native_samples','--test','migration','--test','wasm_plugins','--test','semantic_workflow')
    if ($ReleaseTests) { $arguments += '--release' }
    & cargo @arguments -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'Interpreter-free project and workflow tests failed.' }
}
finally {
    foreach ($key in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($key, $previous[$key], 'Process')
    }
    Pop-Location
}
