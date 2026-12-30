# Development, tests and installers use the same versioned resources.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$data = Join-Path $root 'resources'
foreach ($file in @('native-catalog.json', 'bundled_sample_workspace\bundled_workspace.json',
                    'bundled_sample_workspace\blank\project.db.gz', 'bundled_sample_workspace\blank\project.json',
                    'coach\transport.csv', 'coach\batteries.csv', 'coach\institutions.csv', 'coach\consumer.csv')) {
    if (-not (Test-Path -LiteralPath (Join-Path $data $file) -PathType Leaf)) {
        throw "Native resource missing: resources/$file. Check the source checkout."
    }
}
$env:TEXTFLOW_NATIVE_RESOURCES = $data
