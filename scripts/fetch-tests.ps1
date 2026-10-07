<#
.SYNOPSIS
  Fetch the PS1 test programs into tools/tests (gitignored). Same pins as scripts/fetch-tests.sh
  (which CI runs).

  - JaCzekanski/ps1-tests (MIT), release build-158 -> $FIG_TESTS_DIR/ps1-tests
    (CPU, GPU, GTE, DMA, timers, CD-ROM, MDEC, SPU test EXEs, with psx.log / vram.png references
    recorded on hardware; the prebuilt diffvram tools are not unpacked)
  - SingleStepTests/r3000 (MIT) at scripts/sst-pin.txt -> $FIG_TESTS_DIR/r3000 (24 MB)
  - Fig's own test EXEs (tests/roms) -> $FIG_TESTS_DIR/fig, via scripts/build-test-roms.ps1
    (needs cmake 3.21+ and ninja)

.PARAMETER TestsDir
  Defaults to $env:FIG_TESTS_DIR, else <repo>/tools/tests.
#>
[CmdletBinding()]
param(
    [string]$TestsDir
)
$ErrorActionPreference = 'Stop'
if (-not $TestsDir) {
    $TestsDir = if ($env:FIG_TESTS_DIR) { $env:FIG_TESTS_DIR } else { Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) '..\tools\tests' }
}
New-Item -ItemType Directory -Force $TestsDir | Out-Null
$TestsDir = (Resolve-Path $TestsDir).Path

$url = 'https://github.com/JaCzekanski/ps1-tests/releases/download/build-158/tests.zip'
$sha = '5de0e82854c1a511697a7ade381c2d778ec4b2fff4a7d7ac79e8098c35eb859b'
$dest = Join-Path $TestsDir 'ps1-tests'
$pin = Join-Path $dest '.fig-pin'
if ((Test-Path $pin) -and ((Get-Content $pin -TotalCount 1).Trim() -eq $sha)) {
    Write-Host 'ps1-tests: cached'
} else {
    $zip = Join-Path ([System.IO.Path]::GetTempPath()) "fig-ps1-tests-$PID.zip"
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    $got = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($got -ne $sha) { Remove-Item $zip; throw "ps1-tests: checksum mismatch ($got)" }
    if (Test-Path $dest) { Remove-Item -Recurse -Force $dest }
    Expand-Archive -Path $zip -DestinationPath $dest
    Remove-Item $zip
    $tools = Join-Path $dest 'tools'
    if (Test-Path $tools) { Remove-Item -Recurse -Force $tools }
    Set-Content -Path $pin -Value $sha -NoNewline
    Write-Host 'ps1-tests: build-158'
}

$sst = (Get-Content (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'sst-pin.txt') -TotalCount 1).Trim()
$sstDir = Join-Path $TestsDir 'r3000'
if (-not (Test-Path (Join-Path $sstDir '.git'))) {
    git init -q $sstDir
    git -C $sstDir remote add origin https://github.com/SingleStepTests/r3000.git
}
if ((git -C $sstDir rev-parse -q --verify HEAD 2>$null) -ne $sst) {
    git -C $sstDir fetch -q --depth 1 origin $sst
    git -C $sstDir checkout -q --detach FETCH_HEAD
    Write-Host "r3000 SST: $sst"
} else {
    Write-Host 'r3000 SST: cached'
}

# Fig's own test EXEs (tests/roms), built with the pinned PSn00bSDK into $TestsDir/fig.
& (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'build-test-roms.ps1') -TestsDir $TestsDir

Write-Host ""
Write-Host "done. set:  `$env:FIG_TESTS_DIR = `"$TestsDir`""
