param([switch]$BuildOnly)
$ErrorActionPreference = 'Stop'
$repo = Split-Path $PSScriptRoot -Parent
$out = Join-Path $repo 'target/sdk'
New-Item -ItemType Directory -Path $out -Force | Out-Null
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
if (-not (Test-Path -LiteralPath $vswhere)) { throw 'Visual Studio locator missing' }
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (-not $vs) { throw 'MSVC x86 build tools missing' }
$dev = Join-Path $vs 'Common7/Tools/VsDevCmd.bat'
$include = Join-Path $repo 'sdk/include'
$example = Join-Path $repo 'sdk/examples/ExamplePlugin'
$dll = Join-Path $out 'ExamplePlugin.dll'
$obj = Join-Path $out 'ExamplePlugin.obj'
$implib = Join-Path $out 'ExamplePlugin.lib'
# Exact commands go in a batch file, with quoted paths and no destructive commands.
$script = @"
@echo off
call "$dev" -no_logo -arch=x86 -host_arch=x64
if errorlevel 1 exit /b %errorlevel%
cl.exe /nologo /W4 /WX /O2 /MT /LD /I"$include" "$example/plugin.c" /Fo"$obj" /link /DEF:"$example/plugin.def" /OUT:"$dll" /IMPLIB:"$implib"
if errorlevel 1 exit /b %errorlevel%
cl.exe /nologo /W4 /WX /O2 /MT /LD "$example/legacy.c" /Fo"$out/LegacyPlugin.obj" /link /DEF:"$example/legacy.def" /OUT:"$out/LegacyPlugin.dll" /IMPLIB:"$out/LegacyPlugin.lib"
exit /b %errorlevel%
"@
$batch = Join-Path $out 'build-example.cmd'
[IO.File]::WriteAllText($batch, $script, [Text.Encoding]::ASCII)
& $env:ComSpec /d /c $batch
if ($LASTEXITCODE -ne 0) { throw "SDK sample build failed: $LASTEXITCODE" }
Get-FileHash -LiteralPath $dll -Algorithm SHA256 | Format-List
if (-not $BuildOnly) {
    $previous = $env:SABSE_NATIVE_TEST_PLUGIN
    try {
        $env:SABSE_NATIVE_TEST_PLUGIN = $dll
        Push-Location $repo
        try { cargo test -p sabse-core native_plugins -- --nocapture }
        finally { Pop-Location }
        if ($LASTEXITCODE -ne 0) { throw "native SDK gate failed: $LASTEXITCODE" }
    } finally { $env:SABSE_NATIVE_TEST_PLUGIN = $previous }
}
