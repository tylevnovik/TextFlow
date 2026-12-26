param([string]$ApplicationRoot = '')
$ErrorActionPreference = 'Stop'
if ($ApplicationRoot) {
    $path = Join-Path $ApplicationRoot 'term-share.wasm'
} else {
    $root = Split-Path -Parent $PSScriptRoot
    Push-Location $root
    try {
        & cargo build --locked --manifest-path plugins/rust/Cargo.toml --target-dir target/plugin-sdk --release --target wasm32-unknown-unknown -p term-share
        if ($LASTEXITCODE -ne 0) { throw 'Sample Rust plugin build failed.' }
    } finally {
        Pop-Location
    }
    $path = Join-Path $root 'target\plugin-sdk\wasm32-unknown-unknown\release\term_share.wasm'
}
$env:TEXTFLOW_TEST_WASM = (Resolve-Path -LiteralPath $path).Path
