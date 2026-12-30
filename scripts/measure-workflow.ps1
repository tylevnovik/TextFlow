# Run locked Release builds one at a time, alternating order between samples.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Baseline,
    [Parameter(Mandatory)][string]$Candidate,
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$BaselineResources = $env:TEXTFLOW_NATIVE_RESOURCES,
    [string]$CandidateResources = $env:TEXTFLOW_NATIVE_RESOURCES,
    [ValidateRange(1,200)][int]$Repetitions = 20
)
$ErrorActionPreference = 'Stop'
$programs = @{baseline = (Resolve-Path -LiteralPath $Baseline).Path
              candidate = (Resolve-Path -LiteralPath $Candidate).Path}
if(Test-Path -LiteralPath $OutputDirectory){ throw 'Select an unused output directory.' }
$folder = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$resources = @{baseline=$BaselineResources; candidate=$CandidateResources}
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
$oldResources = $env:TEXTFLOW_NATIVE_RESOURCES
try {
    $env:TEMP = $folder
    $env:TMP = $folder
    $measurements = foreach ($iteration in 1..$Repetitions) {
        foreach($mode in 'cold','hot','layout','style','inspect') {
            $pair = if ($iteration % 2) {'baseline','candidate'} else {'candidate','baseline'}
            foreach($build in $pair) {
                $tag = "$iteration-$mode-$build"
                $jsonPath = Join-Path $folder "$tag.json"
                $logPath = Join-Path $folder "$tag.log"
                $env:TEXTFLOW_NATIVE_RESOURCES = $resources[$build]
                $proc = Start-Process -FilePath $programs[$build] -ArgumentList $mode -WindowStyle Hidden -PassThru -RedirectStandardOutput $jsonPath -RedirectStandardError $logPath
                try {
                    [long]$peak = 0
                    while(-not $proc.WaitForExit(10)){
                        $proc.Refresh()
                        if(-not $proc.HasExited){ $peak = [Math]::Max($peak, $proc.PeakWorkingSet64) }
                    }
                    $proc.WaitForExit()
                    if($proc.ExitCode -ne 0){ throw "Failed $tag. See $logPath" }
                    $record = Get-Content -LiteralPath $jsonPath -Raw | ConvertFrom-Json
                    $elapsed = if ($mode -eq 'inspect') { ($record.times_ms | Measure-Object -Average).Average } else { $record.elapsed_ms }
                    [PSCustomObject]@{iteration=$iteration;mode=$mode;build=$build;elapsed_ms=$elapsed;peak_bytes=$peak;added_bytes=$record.added_bytes;cache_hits=$record.hits;compute_ms=$record.compute_ms;analysis_hit=$record.analysis_hit;whole_hit=$record.whole_hit;checkpoint_hits=$record.checkpoint_hits;tables_sha256=$record.tables_sha256}
                } finally {
                    $proc.Dispose()
                }
            }
        }
    }
    $csvOptions = @{}
    if ($PSVersionTable.PSVersion.Major -lt 6) { $csvOptions['NoTypeInformation'] = $true }
    $measurements | Export-Csv @csvOptions -Encoding utf8 -LiteralPath (Join-Path $folder 'samples.csv')
} finally {
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
    $env:TEXTFLOW_NATIVE_RESOURCES = $oldResources
}
