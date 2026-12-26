# Run from the repo after building the matching application and resources.
# Every worker uses generated inputs, and writes measurements into a new folder.
param(
    [Parameter(Mandatory=$true)][string]$ApplicationRoot,
    [string]$CompatibilityRoot = '',
    [string]$Destination = '',
    [string]$RouteRequest = '',
    [switch]$IncludeEdit,
    [switch]$IncludeArchive,
    [ValidateRange(0,2147483647)][int]$ImportRows = 0,
    [ValidateRange(1,99)][int]$Repeat = 5,
    [ValidateRange(1,99)][int]$LargeTrials = 3,
    [ValidateRange(0,2147483647)][int]$SyntheticRows = 12000
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$python = Join-Path $root 'services\python-engine\.venv\Scripts\python.exe'
$tools = Join-Path $root 'services\python-engine\tools'
$studio = (Resolve-Path -LiteralPath $ApplicationRoot).Path
$compute = Join-Path $studio 'textflow-compute.exe'
if (-not (Test-Path -LiteralPath (Join-Path $studio 'resources\native-catalog.json') -PathType Leaf) -or
    -not (Test-Path -LiteralPath $compute -PathType Leaf)) { throw 'Pass the staged native studio directory.' }
if (($IncludeEdit -or $IncludeArchive) -and $SyntheticRows -eq 0) { throw 'Edit and archive measurements require a generated corpus.' }
if ($RouteRequest) { $RouteRequest = (Resolve-Path -LiteralPath $RouteRequest).Path }
$compatArgs = @()
if ($CompatibilityRoot) {
    $engine = (Resolve-Path -LiteralPath (Join-Path $CompatibilityRoot 'engine\textflow-engine.exe')).Path
    $samples = Join-Path (Split-Path -Parent $engine) '_internal\app\bundled_sample_workspace'
    $compatArgs = @('--compat',$engine)
}
if (-not $Destination) { $Destination = Join-Path $env:TEMP ('tf-measure-' + [guid]::NewGuid().ToString('N')) }
if (Test-Path -LiteralPath $Destination) { throw 'Use a new, empty measurement directory.' }
$out = (New-Item -ItemType Directory -Path $Destination).FullName
Write-Host "Measurement directory: $out"

function Invoke-TextFlowBenchmark([string]$Tool, [string]$Name, [array]$Arguments) {
    $program = Join-Path $tools "benchmark_$Tool.py"
    Write-Host "Measuring $Name"
    & $python $program @Arguments --output (Join-Path $out "$Name.json")
    if ($LASTEXITCODE -ne 0) { throw "Measurement failed: $Name" }
}

$prior = @{}
foreach ($key in @('PYTHONUTF8','TEXTFLOW_THREADS','OPENBLAS_NUM_THREADS','OMP_NUM_THREADS','MKL_NUM_THREADS','NUMEXPR_NUM_THREADS')) {
    $prior[$key] = [Environment]::GetEnvironmentVariable($key)
}
Push-Location $root
try {
    $env:PYTHONUTF8 = '1'
    $env:OPENBLAS_NUM_THREADS = '1'
    $env:OMP_NUM_THREADS = '1'
    $env:MKL_NUM_THREADS = '1'
    $env:NUMEXPR_NUM_THREADS = '1'
    & (Join-Path $PSScriptRoot 'build-kernels.ps1')
    & cargo build --locked --release -p textflow-core --example workflow_probe
    if ($LASTEXITCODE -ne 0) { throw 'Workflow probe build failed.' }
    & cargo build --locked --release -p textflow-kernels --example window_probe
    if ($LASTEXITCODE -ne 0) { throw 'Window probe build failed.' }
    $probe = Join-Path $root 'target\release\examples\workflow_probe.exe'
    $windows = Join-Path $root 'target\release\examples\window_probe.exe'
    $workflow = @('--probe',$probe,'--package',$studio,'--threads',1,6)
    if ($RouteRequest) {
        & cargo build --locked --release -p textflow-compute --example route_probe --example compile_probe
        if ($LASTEXITCODE -ne 0) { throw 'Route probe build failed.' }
        $routeProbe = Join-Path $root 'target\release\examples\route_probe.exe'
        $compileProbe = Join-Path $root 'target\release\examples\compile_probe.exe'
        $env:TEXTFLOW_THREADS = '6'
        Write-Host 'Comparing cold and cached rule compilation'
        $report = & $compileProbe $RouteRequest ([Math]::Max(2,$Repeat))
        if ($LASTEXITCODE -ne 0) { throw 'Rule compilation comparison failed.' }
        [IO.File]::WriteAllLines((Join-Path $out 'compile.json'),[string[]]$report,[Text.UTF8Encoding]::new($false))
    }
    foreach ($threads in @(1,6)) {
        $env:TEXTFLOW_THREADS = "$threads"
        if ($RouteRequest) {
            Write-Host "Comparing joint and independent execution with $threads worker(s)"
            $report = & $routeProbe $RouteRequest $Repeat
            if ($LASTEXITCODE -ne 0) { throw 'Route comparison failed.' }
            $stats = ($report -join [Environment]::NewLine) | ConvertFrom-Json
            if ($stats.threads -ne $threads -or -not $stats.table_digest) { throw 'Missing route statistics.' }
            if ($threads -eq 1) { $routeDigest = $stats.table_digest }
            elseif ($stats.table_digest -ne $routeDigest) { throw 'Route output changed with the number of threads.' }
            [IO.File]::WriteAllLines((Join-Path $out "routes-$threads.json"),[string[]]$report,[Text.UTF8Encoding]::new($false))
        }
        $table = & $windows $Repeat
        if ($LASTEXITCODE -ne 0) { throw 'Window probe failed.' }
        [IO.File]::WriteAllLines((Join-Path $out "windows-$threads.tsv"),[string[]]$table,[Text.UTF8Encoding]::new($false))
        if ($threads -eq 1) { $baseline = $table -replace '^\d+\t(.+)\t[^\t]+$', '$1' }
        elseif (Compare-Object -ReferenceObject $baseline -DifferenceObject ($table -replace '^\d+\t(.+)\t[^\t]+$', '$1')) {
            throw 'Window probe counts or ordered checksums changed across thread settings.'
        }
    }
    Invoke-TextFlowBenchmark parallel parallel @('--binary',$compute,'--threads',1,6,'--repeat',$Repeat)
    Invoke-TextFlowBenchmark io io @('--binary',$compute,'--repeat',$Repeat)
    if ($RouteRequest) {
        Invoke-TextFlowBenchmark io io-routes @('--binary',$compute,'--repeat',$Repeat,'--request',$RouteRequest)
        Invoke-TextFlowBenchmark sessions sessions @('--binary',$compute,'--repeat',$Repeat,'--request',$RouteRequest)
    }
    Invoke-TextFlowBenchmark statistics statistics @('--standalone',$compute,'--repeat',$Repeat)
    Invoke-TextFlowBenchmark similarity similarity @('--standalone',$compute,'--repeat',$Repeat)
    if ($CompatibilityRoot) {
        Invoke-TextFlowBenchmark phrases phrases @($samples,'--repeat',$Repeat)
        Invoke-TextFlowBenchmark phrases phrases-large @($samples,'--repeat',$Repeat,'--all-tables','--add-terms',3)
    }
    Invoke-TextFlowBenchmark workflows teaching ($workflow + @('--repeat',$Repeat) + $compatArgs)
    if ($ImportRows -gt 0) {
        Invoke-TextFlowBenchmark workflows import ($workflow + @('--repeat',$Repeat,'--synthetic',$ImportRows,'--import-only'))
    }
    if ($SyntheticRows -gt 0) {
        $large = $workflow + @('--repeat',$LargeTrials,'--synthetic',$SyntheticRows)
        if ($IncludeEdit) { $large += '--edit-one' }
        if ($IncludeArchive) { $large += '--archive' }
        Invoke-TextFlowBenchmark workflows large $large
    }
    Write-Host "Verified benchmark results: $out"
}
finally {
    foreach ($key in $prior.Keys) {
        [Environment]::SetEnvironmentVariable($key, $prior[$key], 'Process')
    }
    Pop-Location
}
