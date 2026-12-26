param([switch]$SkipKernels)
# Environment for the dev client, replay and side-by-side reader checks.
# New distributions build their own immutable copy of both catalog and template.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$engine = Join-Path $root 'services\python-engine'
$python = Join-Path $engine '.venv\Scripts\python.exe'
$data = Join-Path $root 'target\native-dev'
$priorTemp = $env:TEMP
$priorTmp = $env:TMP
try {
    & (Join-Path $PSScriptRoot 'bootstrap-python.ps1') -Locked
}
finally {
    $env:TEMP = $priorTemp
    $env:TMP = $priorTmp
}
if (-not $SkipKernels) { & (Join-Path $PSScriptRoot 'build-kernels.ps1') }
$null = New-Item -Path $data -ItemType Directory -Force
$env:TEXTFLOW_NATIVE_CATALOG = Join-Path $data 'native-catalog.json'
$env:PYTHONUTF8 = '1'
Push-Location $engine
try {
    & $python tools/build_native_catalog.py $env:TEXTFLOW_NATIVE_CATALOG
    if ($LASTEXITCODE -ne 0) { throw 'Catalog creation failed.' }
    $catalog = Get-Content -LiteralPath $env:TEXTFLOW_NATIVE_CATALOG -Raw -Encoding UTF8 | ConvertFrom-Json
    # Bun can launch Windows PowerShell with a module path inherited from
    # PowerShell 7. Get-FileHash is a module function in 5.1 and may be absent.
    $hash = [System.Security.Cryptography.SHA256]::Create()
    try {
        $digest = $hash.ComputeHash([IO.File]::ReadAllBytes($env:TEXTFLOW_NATIVE_CATALOG))
        $id = [BitConverter]::ToString($digest, 0, 6).Replace('-', '')
    }
    finally { $hash.Dispose() }
    $folder = Join-Path $data "teaching-v4-$($catalog.builtin_samples_revision)-$id"
    if (-not (Test-Path -LiteralPath (Join-Path $folder 'bundled_workspace.json'))) {
        $tmp = Join-Path $data ('teaching-build-' + [guid]::NewGuid().ToString('N'))
        & $python -m app.samples.bundled_workspace --teaching --output $tmp
        if ($LASTEXITCODE -ne 0) { throw 'Teaching data build failed.' }
        $parent = (Resolve-Path -LiteralPath $data).Path
        if ((Split-Path -Parent (Resolve-Path -LiteralPath $tmp).Path) -ne $parent -or
            (Split-Path -Parent ([IO.Path]::GetFullPath($folder))) -ne $parent -or
            (Test-Path -LiteralPath $folder)) { throw 'Unexpected teaching output path.' }
        Move-Item -LiteralPath $tmp -Destination $folder
    }
    $manifest = Get-Content -LiteralPath (Join-Path $folder 'bundled_workspace.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($manifest.source_set -ne 'generated-teaching' -or $manifest.project_count -ne 3 -or
        -not (Test-Path -LiteralPath (Join-Path $folder 'blank\project.db.gz'))) {
        throw 'Invalid teaching workspace.'
    }
    $env:TEXTFLOW_BUNDLED_SAMPLE_WORKSPACE_ROOT = $folder
}
finally {
    Pop-Location
}
