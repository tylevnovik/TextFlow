param(
  [Nullable[int]]$RowLimit = $null,
  [string]$WosSeed = "",
  [string]$IncopatSeed = "",
  [string]$ScopusSeed = "",
  [switch]$AllowRestrictedSampleData,
  [switch]$Native,
  [string]$OutputRoot = ""
)

$ErrorActionPreference = "Stop"

$projectRoot = Split-Path -Parent $PSScriptRoot
$engineRoot = Join-Path $projectRoot "services\python-engine"
$venvPython = Join-Path $engineRoot ".venv\Scripts\python.exe"
$bundledWorkspaceDir = Join-Path $engineRoot "app\bundled_sample_workspace"
$bundledWorkspaceManifest = Join-Path $bundledWorkspaceDir "bundled_workspace.json"
$distDir = Join-Path $engineRoot "dist"
$tempRoot = if ($env:TEXTFLOW_BUILD_TEMP) { Join-Path $env:TEXTFLOW_BUILD_TEMP "sidecar" } else { Join-Path $engineRoot ".tmp" }
$buildStamp = "{0}-{1}" -f (Get-Date -Format "yyyyMMdd-HHmmss"), ([guid]::NewGuid().ToString("N").Substring(0, 8))
$pyinstallerDistRoot = Join-Path $tempRoot "pyinstaller-dist-$buildStamp"
$pyinstallerWorkRoot = Join-Path $tempRoot "pyinstaller-build-$buildStamp"
# PyInstaller records the source entry point relative to its small .spec
# file. Keep those on the same drive even when build artifacts move to D:.
$pyinstallerSpecRoot = Join-Path (Join-Path $engineRoot ".tmp") "pyinstaller-spec-$buildStamp"
$sidecarDir = Join-Path $distDir "textflow-engine"
$sidecarExe = Join-Path $distDir "textflow-engine.exe"
$buildTempRoot = Join-Path $tempRoot "build-temp-$buildStamp"

if ($Native) {
  if (-not $OutputRoot -or $AllowRestrictedSampleData -or $WosSeed -or $IncopatSeed -or $ScopusSeed -or $null -ne $RowLimit) {
    throw 'Native packages require a fresh -OutputRoot and use generated teaching data only.'
  }
  $sidecarDir = [IO.Path]::GetFullPath($OutputRoot)
  if (Test-Path -LiteralPath $sidecarDir) { throw "Engine output already exists: $sidecarDir" }
  $bundledWorkspaceDir = Join-Path $buildTempRoot "teaching"
  $bundledWorkspaceManifest = Join-Path $bundledWorkspaceDir "bundled_workspace.json"
}

function Test-EnginePython {
  if (-not (Test-Path $venvPython)) {
    return $false
  }
  & $venvPython --version *> $null
  return $LASTEXITCODE -eq 0
}

New-Item -ItemType Directory -Path $tempRoot -Force | Out-Null
New-Item -ItemType Directory -Path $buildTempRoot -Force | Out-Null
$env:TEMP = $buildTempRoot
$env:TMP = $buildTempRoot

if (-not (Test-EnginePython)) {
  & (Join-Path $PSScriptRoot "bootstrap-python.ps1") -Locked
  if ($LASTEXITCODE -ne 0 -or -not (Test-EnginePython)) {
    throw "Python engine .venv is not usable. Bootstrap failed."
  }
}

$sampleBuildArgs = @{}
if ($null -ne $RowLimit) {
  $sampleBuildArgs.RowLimit = $RowLimit
}
if ($WosSeed) {
  $sampleBuildArgs.WosSeed = $WosSeed
}
if ($IncopatSeed) {
  $sampleBuildArgs.IncopatSeed = $IncopatSeed
}
if ($ScopusSeed) {
  $sampleBuildArgs.ScopusSeed = $ScopusSeed
}
if ($AllowRestrictedSampleData) {
  $sampleBuildArgs.AllowRestrictedSampleData = $true
}

$uv = Get-Command uv -ErrorAction SilentlyContinue
if (-not $uv) {
  throw "Missing uv. Run .\scripts\bootstrap-python.ps1 first."
}
Push-Location $engineRoot
try {
  & $uv.Source sync --all-extras --locked
  if ($LASTEXITCODE -ne 0) {
    throw "Failed to sync Python engine build dependencies."
  }
}
finally {
  Pop-Location
}

Push-Location $engineRoot
try {
  if ($Native) {
    & (Join-Path $PSScriptRoot "build-kernels.ps1")
    $env:TEXTFLOW_ALLOW_RESTRICTED_SAMPLE_DATA = $null
    & $venvPython -m app.samples.bundled_workspace --teaching --output $bundledWorkspaceDir
    if ($LASTEXITCODE -ne 0) { throw 'Generated teaching workspace failed.' }
    $meta = Get-Content -LiteralPath $bundledWorkspaceManifest -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($meta.source_set -ne 'generated-teaching' -or $meta.project_count -ne 3) { throw 'Unexpected teaching projects.' }
  }
  else {
    & (Join-Path $PSScriptRoot "build-bundled-sample-workspace.ps1") @sampleBuildArgs
    if ($LASTEXITCODE -ne 0) { throw 'Failed to build the bundled sample workspace.' }
  }
  if (-not (Test-Path -LiteralPath $bundledWorkspaceManifest)) { throw 'Missing bundled workspace.' }
  $nodesDir = Join-Path $engineRoot "app\workflow\nodes"
  $nodeModuleNames = Get-ChildItem -LiteralPath $nodesDir -Filter "*.py" -File |
    ForEach-Object { [System.IO.Path]::GetFileNameWithoutExtension($_.Name) } |
    Where-Object { -not $_.StartsWith("_") -and $_ -notin @("loader", "__init__") } |
    Sort-Object

  if (-not $nodeModuleNames) {
    throw "No built-in workflow node modules were found under $nodesDir."
  }

  $builtinListFile = Join-Path $buildTempRoot "builtin-modules.json"
  $json = ConvertTo-Json -InputObject @($nodeModuleNames) -Compress
  [System.IO.File]::WriteAllText($builtinListFile, $json, [System.Text.UTF8Encoding]::new($false))
  $contents = if ($Native) { "_internal" } else { "." }
  $pyInstallerArgs = @(
    "--noconfirm",
    "--clean",
    "--onedir",
    "--contents-directory", $contents,
    "--collect-data", "jieba",
    "--collect-data", "yake",
    "--collect-data", "wordcloud",
    "--add-data", "$builtinListFile;app\workflow\nodes",
    "--add-data", "$projectRoot\textflow.config.json;app",
    "--add-data", "$engineRoot\app\builtin_dictionary_sources;app\builtin_dictionary_sources",
    "--add-data", "$bundledWorkspaceDir;app\bundled_sample_workspace",
    "--name", "textflow-engine",
    "--distpath", $pyinstallerDistRoot,
    "--workpath", $pyinstallerWorkRoot,
    "--specpath", $pyinstallerSpecRoot,
    "main.py"
  )

  if ($Native) {
    $nativeCatalog = Join-Path $buildTempRoot "native-catalog.json"
    & $venvPython tools/build_native_catalog.py $nativeCatalog
    if ($LASTEXITCODE -ne 0) { throw "Catalog generation failed." }
    $kernel = Join-Path $buildTempRoot "textflow_kernels.pyd"
    Copy-Item -LiteralPath (Join-Path $projectRoot "target\python-kernels\release\textflow_kernels.dll") -Destination $kernel
    $abiDll = & $venvPython -c "import pathlib,sys;print(pathlib.Path(sys.base_prefix) / 'python3.dll')"
    if (-not (Test-Path -LiteralPath $abiDll)) { throw "Missing Python stable ABI DLL." }
    $pyInstallerArgs = @(
      "--add-data", "$nativeCatalog;app",
      "--add-binary", "$kernel;.",
      "--add-binary", "$abiDll;.",
      "--exclude-module", "app.api.service",
      "--exclude-module", "fastapi",
      "--exclude-module", "uvicorn",
      "--exclude-module", "pytest",
      "--exclude-module", "tkinter"
    ) + $pyInstallerArgs
  }
  else {
    $pyInstallerArgs = @(
      "--hidden-import", "uvicorn.lifespan.on",
      "--hidden-import", "uvicorn.loops.asyncio",
      "--hidden-import", "uvicorn.protocols.http.h11_impl"
    ) + $pyInstallerArgs
  }
  foreach ($nodeModuleName in $nodeModuleNames) {
    if ($nodeModuleName) {
      $pyInstallerArgs = @("--hidden-import", "app.workflow.nodes.$nodeModuleName") + $pyInstallerArgs
    }
  }

  & $venvPython -m PyInstaller @pyInstallerArgs
  if ($LASTEXITCODE -ne 0) {
    throw "PyInstaller failed to build the Python sidecar."
  }
}
finally {
  Pop-Location
}

if (-not $Native) {
  if (Test-Path -LiteralPath $sidecarDir) {
    $resolved = (Resolve-Path -LiteralPath $sidecarDir).Path
    if ($resolved -ne [IO.Path]::GetFullPath((Join-Path $engineRoot 'dist\textflow-engine'))) {
      throw "Unexpected legacy engine directory: $resolved"
    }
    Remove-Item -LiteralPath $resolved -Recurse -Force
  }
  if (Test-Path -LiteralPath $sidecarExe) { Remove-Item -LiteralPath $sidecarExe -Force }
}
New-Item -ItemType Directory -Path (Split-Path -Parent $sidecarDir) -Force | Out-Null
$stagedEngine = (Resolve-Path -LiteralPath (Join-Path $pyinstallerDistRoot "textflow-engine")).Path
if (-not $stagedEngine.StartsWith([IO.Path]::GetFullPath($tempRoot) + '\', [StringComparison]::OrdinalIgnoreCase)) {
  throw "Unexpected PyInstaller location: $stagedEngine"
}
if ($Native -and ($sidecarDir -ne [IO.Path]::GetFullPath($OutputRoot) -or (Test-Path -LiteralPath $sidecarDir))) {
  throw "Engine destination changed: $sidecarDir"
}
Move-Item -LiteralPath $stagedEngine -Destination $sidecarDir
Write-Host "Sidecar built at $sidecarDir\textflow-engine.exe"
