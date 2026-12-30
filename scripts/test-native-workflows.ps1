# Compatibility entry point. The Rust task accepts both spellings of each switch.
$ErrorActionPreference = 'Stop'
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    & cargo xtask test-workflows @args
    if ($LASTEXITCODE -ne 0) { throw 'cargo xtask test-workflows failed.' }
}
finally { Pop-Location }
