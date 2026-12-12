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
# Firmware v30.20.0, pinned to the linux-firmware commit that added it: the on-chip streamer is matched to this
# exact build, so a future linux-firmware update cannot change what the app loads.
$FwUrl = "https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/rtw88/rtw8822b_fw.bin?id=a50c068b4977be0845596e8294b47199ed2c5e2b"
$FwSha = "a72da690597bfa99d8eb6fc2ab090d18d8ad92ac2befd35db1c9e3662d8d8418"
# NASM assembles the H.264 encoder's x86 code: without it the encoder builds as plain C, several times slower,
# and the recorder drops pictures. Fetched once into tools\ (official release zip, checksum pinned).
$NasmVer = "2.16.03"
$NasmDir = Join-Path $Root "tools\nasm-$NasmVer"
$NasmUrl = "https://www.nasm.us/pub/nasm/releasebuilds/$NasmVer/win64/nasm-$NasmVer-win64.zip"
$NasmSha = "3ee4782247bcb874378d02f7eab4e294a84d3d15f3f6ee2de2f47a46aa7226e6"

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "cargo not found: install Rust from https://rustup.rs and open a new PowerShell window"
}

Write-Host "== NASM (for the H.264 encoder)"
if (Get-Command nasm -ErrorAction SilentlyContinue) {
    Write-Host "using the NASM already installed"
} else {
    if (-not (Test-Path (Join-Path $NasmDir "nasm.exe"))) {
        Write-Host "downloading NASM $NasmVer from nasm.us"
        $Tools = Join-Path $Root "tools"
        New-Item -ItemType Directory -Force -Path $Tools | Out-Null
        $Zip = Join-Path $Tools "nasm.zip"
        Invoke-WebRequest -Uri $NasmUrl -OutFile $Zip -UseBasicParsing
        $got = (Get-FileHash -Algorithm SHA256 $Zip).Hash.ToLower()
        if ($got -ne $NasmSha) { Remove-Item $Zip; throw "NASM download has the wrong checksum ($got)" }
        Expand-Archive -Path $Zip -DestinationPath $Tools -Force
        Remove-Item $Zip
        # the encoder was built without NASM before: build it again
        cargo clean --release -p openh264-sys2
    }
    $env:PATH = "$NasmDir;$env:PATH"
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
    # curl.exe (built into Windows 10 and 11), not Invoke-WebRequest: kernel.org answers browser-like clients,
    # which PowerShell's downloader resembles, with a bot-check web page instead of the file.
    & curl.exe -sSfL -o $Fw $FwUrl
    if ($LASTEXITCODE -ne 0) { if (Test-Path $Fw) { Remove-Item $Fw }; throw "firmware download failed (curl.exe exit $LASTEXITCODE)" }
}
$got = (Get-FileHash -Algorithm SHA256 $Fw).Hash.ToLower()
if ($got -ne $FwSha) { Remove-Item $Fw; throw "firmware\rtw8822b_fw.bin has the wrong checksum ($got): run again (the bad download was deleted)" }

Write-Host "== packaging"
if (Test-Path $Dist) { Remove-Item -Recurse -Force $Dist }
New-Item -ItemType Directory -Force -Path (Join-Path $Dist "firmware") | Out-Null
Copy-Item "target\release\fpv-snowcatcher.exe" $Dist
Copy-Item $Fw (Join-Path $Dist "firmware")
Copy-Item LICENSE, NOTICE.md $Dist
Copy-Item packaging\windows\fix-windows-driver.ps1, packaging\windows\fix-windows-driver.cmd, packaging\windows\undo-windows-driver.cmd $Dist

Write-Host "== done: $Dist\fpv-snowcatcher.exe"
Write-Host "Check the adapter first:  $Dist\fpv-snowcatcher.exe probe   (it must say USB 3)"
