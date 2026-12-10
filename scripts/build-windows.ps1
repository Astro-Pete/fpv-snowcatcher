# Builds FPV_Snowcatcher for Windows 10/11 into dist\FPV_Snowcatcher\ (fpv-snowcatcher.exe + firmware).
#
# One-time setup on the Windows PC:
#   1. Rust:  https://rustup.rs  (rustup-init.exe, default options)
#   2. Microsoft C++ Build Tools: https://visualstudio.microsoft.com/visual-cpp-build-tools/
#      (tick "Desktop development with C++"; the H.264 encoder is compiled from C++ source)
#   3. Git: https://git-scm.com, then:  git clone https://github.com/Astro-Pete/fpv-snowcatcher
#   4. The adapter needs the WinUSB driver instead of Realtek's Wi-Fi driver: run Zadig (https://zadig.akeo.ie),
#      Options > List All Devices, pick the 802.11ac adapter (USB ID 2357 0138), choose WinUSB, Replace Driver.
#      (It then stops working as a Wi-Fi adapter on that PC; reinstall its driver in Device Manager to undo.)
#
# Then double-click build-windows.cmd in the project folder (it runs this script), or in PowerShell:
#   powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1
# and run:  dist\FPV_Snowcatcher\fpv-snowcatcher.exe   (or double-click it)

$ErrorActionPreference = "Stop"
Set-Location (Split-Path -Parent $PSScriptRoot)
$Root = Get-Location
$Dist = Join-Path $Root "dist\FPV_Snowcatcher"
$Fw = Join-Path $Root "firmware\rtw8822b_fw.bin"
$FwUrl = "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtw88/rtw8822b_fw.bin"
$FwSha = "a72da690597bfa99d8eb6fc2ab090d18d8ad92ac2befd35db1c9e3662d8d8418"

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found: install Rust from https://rustup.rs and open a new PowerShell window"
}

Write-Host "== building (release)"
cargo build --release -p fpv-snowcatcher
if ($LASTEXITCODE -ne 0) {
    throw "build failed (if the error mentions cl.exe or link.exe, install the Microsoft C++ Build Tools)"
}

Write-Host "== firmware"
if (-not (Test-Path $Fw)) {
    Write-Host "downloading rtw8822b_fw.bin from linux-firmware"
    New-Item -ItemType Directory -Force -Path (Split-Path $Fw) | Out-Null
    Invoke-WebRequest -Uri $FwUrl -OutFile $Fw -UseBasicParsing
}
$got = (Get-FileHash -Algorithm SHA256 $Fw).Hash.ToLower()
if ($got -ne $FwSha) { throw "firmware\rtw8822b_fw.bin has the wrong checksum ($got): delete it and run again" }

Write-Host "== packaging"
if (Test-Path $Dist) { Remove-Item -Recurse -Force $Dist }
New-Item -ItemType Directory -Force -Path (Join-Path $Dist "firmware") | Out-Null
Copy-Item "target\release\fpv-snowcatcher.exe" $Dist
Copy-Item $Fw (Join-Path $Dist "firmware")
Copy-Item LICENSE, NOTICE.md $Dist

Write-Host "== done: $Dist\fpv-snowcatcher.exe"
Write-Host "Check the adapter first:  $Dist\fpv-snowcatcher.exe probe   (it must say USB 3)"
