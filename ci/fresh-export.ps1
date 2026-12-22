# fresh-export.ps1 -- reproducibility gate for a clean `git archive` export of the SABSE repo.
#
# Audit must-fix MF5 / C20: the M0 tree must be self-contained. This script proves that the
# *committed* repository can validate its own engine-fact fixtures and build/test without any
# access to the research dossier (`sabse-research/`, a workspace sibling outside the repo).
#
# What it does:
#   1. `git archive`s HEAD into `target/fresh-export/` (the directory is recreated every run);
#   2. verifies the vendored frozen fixtures + generated catalogue are present in the export;
#   3. runs, inside the export only:
#        cargo build --workspace --release
#        cargo test --workspace
#        python tools/sync_fixtures.py --check
#        python tools/check_fixtures.py      (must report self-contained mode)
#   4. exits nonzero on the first failure, leaving the export in place for triage.
#
# The archive is taken with `-c core.autocrlf=false -c core.eol=lf` so exported blobs are
# byte-faithful regardless of this machine's Git EOL conversion. The committed `.gitattributes`
# (audit MF1, Lead-owned) now pins `fixtures/**` and the vendored Lua tree to `-text`, but this
# gate deliberately does not depend on the operator's local Git configuration.
#
# -PendingChanges is a pre-commit rehearsal, NOT the CI gate: it overlays the fixtures-lane
# working-tree paths (fixtures/, tools/, crates/sabse-catalogue/, ci/fresh-export.ps1) onto the
# HEAD export, so the MF5 change set can be proven green before the Lead commits it.
#
# No game launch/install; writes only under `target/` (and removes its own export tarball).
#
# Usage (from anywhere):
#   pwsh -File ci/fresh-export.ps1
#   pwsh -File ci/fresh-export.ps1 -PendingChanges
#   pwsh -File ci/fresh-export.ps1 -KeepExport

[CmdletBinding()]
param(
    [switch]$PendingChanges,
    [switch]$KeepExport
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$exportRoot = Join-Path $repo 'target'
$export = Join-Path $exportRoot 'fresh-export'
$archive = Join-Path $exportRoot 'fresh-export.tar'
$failures = 0

function Write-Step([string]$Name) {
    Write-Host ''
    Write-Host "=== $Name ==="
}

function Invoke-Step([string]$Name, [scriptblock]$Body) {
    Write-Step $Name
    & $Body
    Write-Host "PASS: $Name"
}

function Assert-NativeOk([string]$What) {
    if ($LASTEXITCODE -ne 0) {
        throw "$What exited $LASTEXITCODE"
    }
}

Write-Host "fresh-export: repository $repo"
if (-not (Test-Path (Join-Path $repo '.git'))) {
    Write-Host "FAIL: $repo is not a git repository root (expected the SABSE repo checkout)"
    exit 1
}
$toplevel = (& git -C $repo rev-parse --show-toplevel 2>$null)
if ($LASTEXITCODE -ne 0 -or -not $toplevel) {
    Write-Host 'FAIL: git rev-parse --show-toplevel failed'
    exit 1
}
if ((Resolve-Path $toplevel).Path.TrimEnd('\', '/') -ne (Resolve-Path $repo).Path.TrimEnd('\', '/')) {
    Write-Host "FAIL: $repo is not the git repository root (toplevel is $toplevel)"
    exit 1
}

# --- 1. export committed HEAD -----------------------------------------------------------------
Write-Step 'export HEAD via git archive'
$head = (& git -C $repo rev-parse --short HEAD)
Assert-NativeOk 'git rev-parse HEAD'
Write-Host "fresh-export: HEAD $head"

# Guard the only path this script ever deletes: $exportRoot/fresh-export.
$expectedExportParent = (Join-Path (Resolve-Path $repo).Path 'target')
if (-not $export.StartsWith($expectedExportParent, [System.StringComparison]::OrdinalIgnoreCase)) {
    Write-Host "FAIL: refusing to clean unexpected export path: $export"
    exit 1
}
if (Test-Path $export) { Remove-Item -Recurse -Force $export }
if (Test-Path $archive) { Remove-Item -Force $archive }
New-Item -ItemType Directory -Force $export | Out-Null
New-Item -ItemType Directory -Force $exportRoot | Out-Null

try {
    & git -C $repo -c core.autocrlf=false -c core.eol=lf archive --format=tar -o $archive HEAD
    Assert-NativeOk 'git archive'
    & tar -xf $archive -C $export
    Assert-NativeOk 'tar extraction'
}
finally {
    if (Test-Path $archive) { Remove-Item -Force $archive }
}
$exportedFiles = (Get-ChildItem -Recurse -File $export | Measure-Object).Count
Write-Host "fresh-export: extracted $exportedFiles files to $export"
if ($exportedFiles -eq 0) {
    Write-Host 'FAIL: git archive produced an empty export'
    exit 1
}

# --- 2. pre-commit rehearsal overlay (optional, never a CI gate) ------------------------------
if ($PendingChanges) {
    Write-Step 'overlay pending fixtures-lane changes (rehearsal)'
    Write-Host 'WARNING: -PendingChanges is a pre-commit rehearsal, not the committed CI gate.'
    $overlay = @('fixtures', 'tools', 'crates\sabse-catalogue', 'ci\fresh-export.ps1')
    foreach ($relative in $overlay) {
        $source = Join-Path $repo $relative
        $destination = Join-Path $export $relative
        if (-not (Test-Path $source)) {
            Write-Host "FAIL: overlay path missing in working tree: $relative"
            exit 1
        }
        if (Test-Path $destination) {
            # Directory already present in the HEAD export: merge the working-tree *contents*
            # (PowerShell would otherwise create `destination\<basename>`).
            Copy-Item -Path (Join-Path $source '*') -Destination $destination -Recurse -Force
        } else {
            Copy-Item -Path $source -Destination $destination -Recurse -Force
        }
        Write-Host "  overlaid: $relative"
    }
    # The overlay must actually replace the stale HEAD test/tool files, not nest them.
    if (Test-Path (Join-Path $export 'tools\tools')) {
        Write-Host 'FAIL: overlay nested tools/tools -- overlay logic is wrong'
        exit 1
    }
    if (-not (Select-String -Path (Join-Path $export 'crates\sabse-catalogue\tests\fixtures.rs') -Pattern 'source_provenance_matches_the_vendored_fixtures' -Quiet)) {
        Write-Host 'FAIL: overlay did not replace crates/sabse-catalogue/tests/fixtures.rs'
        exit 1
    }
}

# --- 3. the export must contain the vendored fixtures (i.e. they must be committed) ----------
Write-Step 'export self-containment: vendored fixtures + tooling present'
$required = @(
    'fixtures/frozen/EngineCatalog.json',
    'fixtures/frozen/builds.json',
    'fixtures/frozen/addresses.json',
    'fixtures/frozen/PROVENANCE.md',
    'tools/sync_fixtures.py',
    'tools/check_fixtures.py',
    'ci/fresh-export.ps1',
    'crates/sabse-catalogue/src/generated/manifest.rs',
    'crates/sabse-catalogue/tests/fixtures.rs'
)
$missing = @()
foreach ($relative in $required) {
    if (-not (Test-Path (Join-Path $export $relative))) { $missing += $relative }
}
if ($missing.Count -gt 0) {
    Write-Host 'FAIL: the HEAD export is missing files the fixtures gate needs:'
    $missing | ForEach-Object { Write-Host "  missing: $_" }
    Write-Host ''
    Write-Host 'The export contains only files committed at HEAD. The Lead must commit the MF5 file set'
    Write-Host '(or re-run with -PendingChanges for a pre-commit rehearsal). Current fixtures-lane git status:'
    & git -C $repo status --porcelain -- fixtures tools crates/sabse-catalogue ci/fresh-export.ps1
    exit 1
}
$dossier = Join-Path (Split-Path $export -Parent) 'sabse-research'
Write-Host "PASS: required fixture/tooling files present in the export ($($required.Count) checked)"
Write-Host "fresh-export: export parent does not contain a research dossier (self-contained run): $( -not (Test-Path $dossier) )"

# --- 4. build + test inside the isolated export ------------------------------------------------
$savedTarget = $env:CARGO_TARGET_DIR
$savedColor = $env:CARGO_TERM_COLOR
Push-Location $export
try {
    $env:CARGO_TARGET_DIR = Join-Path $export 'target'
    $env:CARGO_TERM_COLOR = 'never'

    Invoke-Step 'cargo build --workspace --release (in export)' {
        & cargo build --workspace --release
        Assert-NativeOk 'cargo build --workspace --release'
    }
    Invoke-Step 'cargo test --workspace (in export)' {
        & cargo test --workspace
        Assert-NativeOk 'cargo test --workspace'
    }
    Invoke-Step 'python tools/sync_fixtures.py --check (in export, no dossier)' {
        & python -I tools/sync_fixtures.py --check
        Assert-NativeOk 'python tools/sync_fixtures.py --check'
    }
    Invoke-Step 'python tools/check_fixtures.py (in export, self-contained mode required)' {
        $fixtureOutput = (& python -I tools/check_fixtures.py 2>&1 | ForEach-Object { "$_" })
        $fixtureOutput | ForEach-Object { Write-Host $_ }
        Assert-NativeOk 'python tools/check_fixtures.py'
        if (-not (($fixtureOutput -join "`n") -match 'self-contained mode')) {
            throw 'fixture gate did not run in self-contained mode (it saw a research dossier)'
        }
    }
}
catch {
    $failures = 1
    Write-Host ''
    Write-Host "FAIL: fresh-export gate: $_"
}
finally {
    Pop-Location
    $env:CARGO_TARGET_DIR = $savedTarget
    $env:CARGO_TERM_COLOR = $savedColor
}

if ($failures -ne 0) {
    Write-Host ''
    Write-Host "fresh-export: FAILED (export kept for triage: $export)"
    exit 1
}

if (-not $KeepExport) {
    Remove-Item -Recurse -Force $export
}
Write-Host ''
Write-Host "fresh-export: PASS -- committed HEAD $head builds, tests and validates its own frozen fixtures"
Write-Host '  (no research-dossier access; vendored fixtures under fixtures/frozen/)'
if ($KeepExport) { Write-Host "  export kept: $export" }
exit 0
