param([switch]$ComputeOnly)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$oldFlags = $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
$target = 'x86_64-pc-windows-msvc'
Push-Location $root
try {
    & (Join-Path $PSScriptRoot 'prepare-test-plugin.ps1')
    # Apply the same runtime linkage to zstd, SQLite and every Rust dependency.
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "$oldFlags -Ctarget-feature=+crt-static".Trim()
    $arguments = @('build','--locked','--release','--target',$target,'-p','textflow-compute','-p','textflow-infer')
    if (-not $ComputeOnly) { $arguments += @('-p','textflow-studio') }
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Release binary compilation failed.' }
    $buildRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
    Write-Host "Native release binaries are in $buildRoot\$target\release"
}
finally {
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = $oldFlags
    Pop-Location
}
