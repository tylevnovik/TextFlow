param([string]$ApplicationRoot = '')
$ErrorActionPreference = 'Stop'
if ($ApplicationRoot) {
    $path = Join-Path $ApplicationRoot 'term-share.wasm'
} else {
    $root = Split-Path -Parent $PSScriptRoot
    Push-Location $root
    try {
        $buildRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
        if (-not [IO.Path]::IsPathRooted($buildRoot)) { $buildRoot = Join-Path $root $buildRoot }
        $sdk = Join-Path $buildRoot 'plugin-sdk'
        & cargo build --locked --manifest-path plugins/rust/Cargo.toml --target-dir $sdk --release --target wasm32-unknown-unknown -p term-share
        if ($LASTEXITCODE -ne 0) { throw 'Sample Rust plugin build failed.' }
        $path = Join-Path $sdk 'wasm32-unknown-unknown\release\term_share.wasm'
    } finally {
        Pop-Location
    }
}
$env:TEXTFLOW_TEST_WASM = (Resolve-Path -LiteralPath $path).Path
