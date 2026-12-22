# Build and test an isolated copy of the current working tree, including uncommitted files.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$tag = Get-Date -Format 'yyyyMMdd-HHmmss'
$export = Join-Path $env:TEMP "sabse-working-tree-export-$tag"
if (Test-Path -LiteralPath $export) { throw "Export destination already exists: $export" }
New-Item -ItemType Directory -Path $export | Out-Null

$excluded = @((Join-Path $root '.git'), (Join-Path $root 'target'), (Join-Path $root 'output'))
& robocopy.exe $root $export /E /XD $excluded /R:1 /W:1 /NFL /NDL /NP | Out-Host
$copyExit = $LASTEXITCODE
if ($copyExit -ge 8) { throw "Working-tree export copy failed (robocopy $copyExit)" }

Write-Host "working-tree-export: copied current source to $export (robocopy $copyExit)"
Push-Location $export
try {
    & pwsh -NoProfile -File (Join-Path $export 'ci/check.ps1') -AllowPathDependentArtifactHashes
    if ($LASTEXITCODE -ne 0) { throw "Export CI failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
Write-Host 'working-tree-export: PASS (isolated current-source build and checks)'
