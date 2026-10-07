<#
.SYNOPSIS
  Build Fig's own test EXEs (tests/roms, MIT) into $FIG_TESTS_DIR/fig. Windows twin of
  scripts/build-test-roms.sh (which CI runs), with the same pins (scripts/rom-toolchain-pin.txt).

  The toolchain is PSn00bSDK v0.24's prebuilt win32 release (libpsn00b MPL-2.0, GCC 12.3 GPLv3),
  cached in $FIG_TESTS_DIR/psn00bsdk. It is used only to build the EXEs. Needs cmake and ninja on
  PATH. Run with pwsh.

.PARAMETER TestsDir
  Defaults to $env:FIG_TESTS_DIR, else <repo>/tools/tests.
#>
[CmdletBinding()]
param(
    [string]$TestsDir
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
if (-not $TestsDir) {
    $TestsDir = if ($env:FIG_TESTS_DIR) { $env:FIG_TESTS_DIR } else { Join-Path $root 'tools\tests' }
}
New-Item -ItemType Directory -Force $TestsDir | Out-Null
$TestsDir = (Resolve-Path $TestsDir).Path

$pin = Get-Content (Join-Path $root 'scripts\rom-toolchain-pin.txt') | Where-Object { $_ -like 'PSn00bSDK-0.24-win32.zip *' }
$zipName, $sha = $pin -split ' '
$url = "https://github.com/Lameguy64/PSn00bSDK/releases/download/v0.24/$zipName"
$cache = Join-Path $TestsDir 'psn00bsdk'
$sdk = Join-Path $cache 'PSn00bSDK-0.24-win32'
$pinFile = Join-Path $cache '.fig-pin'
if ((Test-Path $pinFile) -and ((Get-Content $pinFile -TotalCount 1).Trim() -eq $sha)) {
    Write-Host 'PSn00bSDK: cached'
} else {
    $zip = Join-Path ([System.IO.Path]::GetTempPath()) "fig-psn00bsdk-$PID.zip"
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    $got = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($got -ne $sha) { Remove-Item $zip; throw "PSn00bSDK: checksum mismatch ($got)" }
    if (Test-Path $cache) { Remove-Item -Recurse -Force $cache }
    Expand-Archive -Path $zip -DestinationPath $cache
    Remove-Item $zip
    Set-Content -Path $pinFile -Value $sha -NoNewline
    Write-Host 'PSn00bSDK: v0.24'
}

$build = Join-Path $TestsDir 'fig-build'
if (Test-Path $build) { Remove-Item -Recurse -Force $build }
$env:PATH = "$(Join-Path $sdk 'bin');$env:PATH"
$toolchain = (Join-Path $sdk 'lib\libpsn00b\cmake\sdk.cmake') -replace '\\', '/'
cmake -G Ninja -S (Join-Path $root 'tests\roms') -B $build "-DCMAKE_TOOLCHAIN_FILE=$toolchain" "-DPSN00BSDK_TC=$($sdk -replace '\\', '/')" -DCMAKE_BUILD_TYPE=Release -Wno-dev | Out-Null
if ($LASTEXITCODE) { throw 'cmake configure failed' }
cmake --build $build
if ($LASTEXITCODE) { throw 'cmake build failed' }
$out = Join-Path $TestsDir 'fig'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item (Join-Path $build '*.exe') $out
Get-ChildItem $out
