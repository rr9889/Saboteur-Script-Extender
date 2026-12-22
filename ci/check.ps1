# Offline CI for SABSE — no game, no install, no network assumptions beyond a warm cargo cache.
# Usage:
#   pwsh -File ci/check.ps1          # fast gate (working tree)
#   pwsh -File ci/check.ps1 -Full    # incl. ci/fresh-export.ps1 (isolated git-archive export build)
param([switch]$Full, [switch]$AllowPathDependentArtifactHashes)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
$env:CARGO_TARGET_DIR = Join-Path $root 'target'

$fail = 0
function Step($name, [scriptblock]$body) {
    Write-Host "`n=== $name ==="
    try {
        & $body
        if ($null -ne $LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "exit code $LASTEXITCODE" }
        Write-Host "PASS: $name"
    } catch {
        Write-Host "FAIL: $name — $_"
        $script:fail = 1
    }
}

# Dev-profile tests: the release profile is panic=abort (FFI safety), which the test harness cannot use.
Step 'cargo fmt --check'               { cargo fmt --all -- --check }
Step 'cargo clippy -D warnings'        { cargo clippy --workspace --all-targets -- -D warnings }
Step 'cargo build --workspace (dev)'   { cargo build --workspace }
Step 'cargo test --workspace (dev)'    { cargo test --workspace }
Step 'cargo build --release (i686)'    { cargo build --workspace --release }
Step 'fake host selftest'              { cargo run -p sabse-fakehost -- selftest }
Step 'fake host M1 smoke'              { cargo run -p sabse-fakehost -- smoke }
Step 'catalogue fixture checks'        { python tools/check_fixtures.py }
Step 'authoring/editor handoff checks' { python -B ci/sabse_cli_test.py }
Step 'core is i686 + static CRT'       {
    $dll = Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR 'i686-pc-windows-msvc\release') -Filter 'sabse_core.dll' -ErrorAction Stop
    # Import-table parse (not a byte grep): i386 machine + no dynamic CRT imports.
    python tools/check_imports.py $dll.FullName --expect-static-crt
    if ($LASTEXITCODE -ne 0) { throw "check_imports failed ($LASTEXITCODE)" }
    $hash = (Get-FileHash $dll.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    Write-Host "sabse_core.dll sha256: $hash"
}
Step 'release artifacts recorded'      {
    $dll = Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR 'i686-pc-windows-msvc\release') -Filter 'sabse_core.dll' -ErrorAction Stop
    $exe = Get-ChildItem (Join-Path $env:CARGO_TARGET_DIR 'i686-pc-windows-msvc\release') -Filter 'sabse-fakehost.exe' -ErrorAction Stop
    $lines = @()
    foreach ($f in @($dll, $exe)) {
        $h = (Get-FileHash $f.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        $line = ("{0}`t{1}`t{2}" -f $f.Name, $f.Length, $h)
        $lines += $line
        Write-Host $line
    }
    # M0 remains the historical baseline; the reviewed v1.0 artifact record takes precedence here.
    # Clean exports of the committed M0 tree naturally use the M0 record until v1.0 is committed.
    $artifactDoc = if (Test-Path 'docs/V1_ARTIFACTS.txt') { 'docs/V1_ARTIFACTS.txt' } else { 'docs/M0_ARTIFACTS.txt' }
    if (Test-Path $artifactDoc) {
        $expected = Get-Content $artifactDoc | Where-Object { $_ -match '^sabse' }
        foreach ($line in $lines) {
            if ($expected -notcontains $line) {
                if (-not $AllowPathDependentArtifactHashes) {
                    throw "artifact mismatch vs ${artifactDoc}: '$line' not recorded"
                }
                $artifactShape = ($line -split "`t")[0..1] -join "`t"
                $shapeRecorded = $expected | Where-Object { ($_ -split "`t")[0..1] -join "`t" -eq $artifactShape }
                if (-not $shapeRecorded) { throw "artifact name/size mismatch vs ${artifactDoc}: '$line'" }
                Write-Host "artifact size matches; isolated-path hash differs: $line"
            }
        }
        Write-Host "artifacts match ${artifactDoc}"
    }
}
if ($Full) {
    Step 'fresh-export reproducibility' { pwsh -NoProfile -File ci/fresh-export.ps1 }
    Step 'working-tree export reproducibility' { pwsh -NoProfile -File ci/working-tree-export.ps1 }
}
Step 'docs exist'                      {
    foreach ($f in @('README.md','IMPLEMENTATION_LOG.md','LICENSE','NOTICE.md','docs/M0_ACCEPTANCE.md','docs/TOOLCHAIN.md','docs/V1_ACCEPTANCE.md','docs/V1_ARTIFACTS.txt','docs/CONTENT_INTEGRATION.md')) {
        if (-not (Test-Path $f)) { throw "missing $f" }
    }
}

Write-Host ""
if ($fail -ne 0) { Write-Host 'CI FAILED'; exit 1 } else { Write-Host 'CI PASSED (offline, no game)'; exit 0 }

