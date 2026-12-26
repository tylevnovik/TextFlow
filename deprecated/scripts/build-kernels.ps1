$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$python = Join-Path $root 'services\python-engine\.venv\Scripts\python.exe'
if (-not (Test-Path -LiteralPath $python)) {
    & (Join-Path $PSScriptRoot 'bootstrap-python.ps1') -Locked
}
$prior = $env:PYO3_PYTHON
Push-Location $root
try {
    $env:PYO3_PYTHON = $python
    # The rlib and the extension share a crate. Keep the non-Python DLL
    # produced by a standalone release build out of the extension directory.
    $artifacts = Join-Path $root 'target\python-kernels'
    & cargo build --locked --release --target-dir $artifacts -p textflow-kernels --features python
    if ($LASTEXITCODE -ne 0) { throw 'Rust statistics kernel build failed.' }
    if (-not (Test-Path -LiteralPath (Join-Path $artifacts 'release\textflow_kernels.dll') -PathType Leaf)) {
        throw 'Missing target\python-kernels\release\textflow_kernels.dll.'
    }
}
finally {
    $env:PYO3_PYTHON = $prior
    Pop-Location
}
