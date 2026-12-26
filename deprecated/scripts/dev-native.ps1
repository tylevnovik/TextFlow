$ErrorActionPreference = 'Stop'
& (Join-Path $PSScriptRoot 'prepare-native.ps1')
Push-Location (Split-Path -Parent $PSScriptRoot)
try {
    & cargo build --locked -p textflow-infer
    if ($LASTEXITCODE -ne 0) { throw "Local inference worker compilation failed." }
    & cargo run --locked -p textflow-studio
    if ($LASTEXITCODE -ne 0) { throw "Desktop exited with code $LASTEXITCODE." }
}
finally { Pop-Location }
