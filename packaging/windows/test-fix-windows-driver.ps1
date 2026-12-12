# Tests fix-windows-driver.ps1 on a Windows machine with no adapter (GitHub's, which are thrown away afterwards).
# It makes a stand-in device with the adapter's USB ID and a competing driver dated later than the WinUSB one, and
# checks which of them Windows chooses. Not for a real PC: it adds test drivers and certificates.
param([switch]$ThrowawayMachine)
$ErrorActionPreference = 'Stop'
if (-not $ThrowawayMachine) { throw 'Only for a throwaway machine (-ThrowawayMachine)' }

$Fix = Join-Path $PSScriptRoot 'fix-windows-driver.ps1'
$Key = 'VID_2357&PID_0116'
$Tmp = Join-Path $env:TEMP 'fpv-driver-test'
New-Item -ItemType Directory -Force $Tmp | Out-Null
$script:Failed = 0

function Check([string]$what, [bool]$good) {
    if ($good) { Write-Host ('PASS  ' + $what) -ForegroundColor Green }
    else { Write-Host ('FAIL  ' + $what) -ForegroundColor Red; $script:Failed++ }
}

function Run-Fix([string[]]$list) {
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $Fix @list | Out-Host
    $LASTEXITCODE
}

function Own-Packages {
    @(Get-ChildItem "$env:windir\INF\oem*.inf" | Where-Object { [IO.File]::ReadAllText($_.FullName) -match 'Provider\s*=\s*"FPV_Snowcatcher"' })
}

# A signed driver package for the adapter's ID that does nothing (no service), with a given date
function Add-Rival([string]$name, [string]$date) {
    $d = Join-Path $Tmp $name
    if (Test-Path $d) { Remove-Item -Recurse -Force $d }
    New-Item -ItemType Directory -Force "$d\p" | Out-Null
    $inf = @"
[Version]
Signature   = "`$Windows NT`$"
Class       = USBDevice
ClassGuid   = {88BAE032-5A81-49f0-BC3D-A4FF138216D6}
Provider    = "$name"
CatalogFile = $name.cat
DriverVer   = $date,1.0.0.1
PnpLockdown = 1
[Manufacturer]
"$name" = Adapter,NTamd64
[Adapter.NTamd64]
"$name" = Nothing_Install, USB\$Key
[Nothing_Install]
[Nothing_Install.Services]
AddService = ,2
"@
    [IO.File]::WriteAllText("$d\p\$name.inf", (($inf -replace "`r`n", "`n") -replace "`n", "`r`n"), [Text.Encoding]::ASCII)
    New-FileCatalog -Path "$d\p" -CatalogFilePath "$d\$name.cat" -CatalogVersion 2.0 | Out-Null
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject "CN=$name test" -CertStoreLocation Cert:\LocalMachine\My
    Export-Certificate -Cert $cert -FilePath "$d\c.cer" | Out-Null
    Import-Certificate "$d\c.cer" -CertStoreLocation Cert:\LocalMachine\Root | Out-Null
    Import-Certificate "$d\c.cer" -CertStoreLocation Cert:\LocalMachine\TrustedPublisher | Out-Null
    Set-AuthenticodeSignature -FilePath "$d\$name.cat" -Certificate $cert -HashAlgorithm SHA256 | Out-Null
    Copy-Item "$d\$name.cat" "$d\p"
    & pnputil.exe /add-driver "$d\p\$name.inf" | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "test driver $name was not accepted ($LASTEXITCODE)" }
}

Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;
// A device that exists only in Windows' device list, with a hardware ID of our choosing
public static class StandIn {
    [StructLayout(LayoutKind.Sequential)]
    struct Data { public int size; public Guid cls; public uint inst; public IntPtr reserved; }
    [DllImport("setupapi.dll", SetLastError = true)]
    static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid cls, IntPtr wnd);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool SetupDiCreateDeviceInfoW(IntPtr set, string name, ref Guid cls, string description, IntPtr wnd, uint flags, ref Data d);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool SetupDiSetDeviceRegistryPropertyW(IntPtr set, ref Data d, uint prop, byte[] buf, int len);
    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiCallClassInstaller(uint what, IntPtr set, ref Data d);
    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool SetupDiGetDeviceInstanceIdW(IntPtr set, ref Data d, StringBuilder id, int len, IntPtr need);
    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);
    [DllImport("newdev.dll", SetLastError = true)]
    static extern bool DiInstallDevice(IntPtr wnd, IntPtr set, ref Data d, IntPtr driver, uint flags, out bool reboot);
    static void Must(bool ok, string what) {
        if (!ok) { int e = Marshal.GetLastWin32Error(); throw new Exception(what + ": 0x" + e.ToString("x8") + " " + new Win32Exception(e).Message); }
    }
    public static string Note = "";
    public static string Make(string hardwareId) {
        Guid cls = new Guid("88BAE032-5A81-49f0-BC3D-A4FF138216D6");
        IntPtr set = SetupDiCreateDeviceInfoList(ref cls, IntPtr.Zero);
        Data d = new Data();
        d.size = Marshal.SizeOf(typeof(Data));
        Must(SetupDiCreateDeviceInfoW(set, "FPVTEST", ref cls, "FPV_Snowcatcher test device", IntPtr.Zero, 1, ref d), "create");
        byte[] ids = Encoding.Unicode.GetBytes(hardwareId + "\0\0");
        Must(SetupDiSetDeviceRegistryPropertyW(set, ref d, 1, ids, ids.Length), "hardware ID");
        Must(SetupDiCallClassInstaller(0x19, set, ref d), "register");
        var id = new StringBuilder(400);
        Must(SetupDiGetDeviceInstanceIdW(set, ref d, id, id.Capacity, IntPtr.Zero), "instance");
        // no driver named: Windows picks the best match itself, as for a newly plugged-in device
        bool reboot;
        bool ok = DiInstallDevice(IntPtr.Zero, set, ref d, IntPtr.Zero, 0, out reboot);
        Note = ok ? "installed" : "install: 0x" + Marshal.GetLastWin32Error().ToString("x8");
        SetupDiDestroyDeviceInfoList(set);
        return id.ToString();
    }
}
"@

# Plugs in a new stand-in adapter and returns the provider of the driver Windows gave it
function Chosen([string]$name) {
    $id = [StandIn]::Make("USB\$Key")
    $p = $null
    for ($i = 0; $i -lt 20 -and -not $p; $i++) {
        Start-Sleep -Milliseconds 500
        $p = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_DriverProvider' -ErrorAction SilentlyContinue).Data
    }
    $inf = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_DriverInfPath' -ErrorAction SilentlyContinue).Data
    $rank = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_DriverRank' -ErrorAction SilentlyContinue).Data
    Write-Host ("      $name ($id, $([StandIn]::Note)): $p, $inf, rank " + ('0x{0:x8}' -f $rank))
    & pnputil.exe /remove-device $id | Out-Null
    $p
}

Write-Host ('Windows ' + [Environment]::OSVersion.Version + ', PowerShell ' + $PSVersionTable.PSVersion)

# the cause: an old WinUSB-like package against a newer Wi-Fi-like one
Add-Rival 'OldLikeZadig' '06/02/2012'
Check 'alone, the 2012 driver is used' ((Chosen 'a1') -eq 'OldLikeZadig')
Add-Rival 'NewLikeRealtek' '06/02/2024'
Check 'cause: the newer driver beats the 2012 one' ((Chosen 'a2') -eq 'NewLikeRealtek')

# the fix
Check 'a wrong ID is refused' ((Run-Fix @('-Id', 'zzzz', '-Yes')) -eq 1)
Check 'nothing plugged in, no ID: changes nothing' (((Run-Fix @('-Yes')) -eq 1) -and ((Own-Packages).Count -eq 0))
Check 'the script installs its package' (((Run-Fix @('-Id', '2357:0116', '-Yes')) -eq 0) -and ((Own-Packages).Count -eq 1))
$certs = @(Get-ChildItem Cert:\LocalMachine\My, Cert:\LocalMachine\Root, Cert:\LocalMachine\TrustedPublisher | Where-Object { $_.Subject -like '*FPV_Snowcatcher WinUSB*' })
Check 'no certificate or key is left behind' ($certs.Count -eq 0)
Check 'fix: WinUSB beats the newer driver' ((Chosen 'a3') -eq 'FPV_Snowcatcher')
Add-Rival 'FutureRealtek' '06/02/2035'
Check 'fix: and one dated years later' ((Chosen 'a4') -eq 'FPV_Snowcatcher')
Check 'run again: replaces its package, not a second one' (((Run-Fix @('-Id', '2357:0116', '-Yes')) -eq 0) -and ((Own-Packages).Count -eq 1))
Check '-Check runs' ((Run-Fix @('-Check', '-Yes')) -eq 0)

# undo: back to how it was, also after Zadig (provider libwdi, dated to win if it were left) and version 0.2 of the
# script, which turned off driver downloads with these three settings
$wu = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
$wizard = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DriverSearching'
$search = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching'
function Set-Dword([string]$path, [string]$name, [int]$value) {
    if (-not (Test-Path $path)) { New-Item -Path $path -Force | Out-Null }
    Set-ItemProperty -Path $path -Name $name -Value $value -Type DWord
}
function Read-Updates {
    $v = @()
    foreach ($x in @($wu, 'ExcludeWUDriversInQualityUpdate'), @($search, 'SearchOrderConfig'), @($wizard, 'DriverUpdateWizardWuSearchEnabled')) {
        $k = Get-Item -LiteralPath $x[0] -ErrorAction SilentlyContinue
        $n = $null
        if ($k) { $n = $k.GetValue($x[1]) }
        if ($null -eq $n) { $v += '-' } else { $v += [string]$n }
    }
    $v -join ' '
}
Write-Host ('      Windows Update settings at the start: ' + (Read-Updates))
$other = 'VID_0BDA&PID_2838' # an RTL-SDR dongle on Zadig's driver, which is none of the script's business
Add-Rival 'libwdi' '06/02/2036'
$mine = $Key
$Key = $other
Add-Rival 'libwdi' '06/02/2012'
$Key = $mine
Set-Dword $wu 'ExcludeWUDriversInQualityUpdate' 1
Set-Dword $search 'SearchOrderConfig' 0
Set-Dword $wizard 'DriverUpdateWizardWuSearchEnabled' 0
Check 'the undo runs' ((Run-Fix @('-Remove', '-Yes')) -eq 0)
Check 'undo: the package is gone' ((Own-Packages).Count -eq 0)
Check 'undo: Windows Update settings are as Windows comes' ((Read-Updates) -eq '- 1 -')
Check 'undo: the Wi-Fi-like driver is used, not WinUSB' ((Chosen 'a5') -eq 'FutureRealtek')
$left = @(Get-ChildItem "$env:windir\INF\oem*.inf" | Where-Object { (Get-Content $_.FullName -Raw) -like ('*' + $other + '*') })
Check 'undo: another device''s Zadig driver is left alone' ($left.Count -eq 1)
Check 'undo again: nothing left to do' ((Run-Fix @('-Remove', '-Yes')) -eq 0)
Set-Dword $wu 'ExcludeWUDriversInQualityUpdate' 1
[void](Run-Fix @('-Remove', '-Yes'))
Check 'undo: a policy the script did not set is left alone' ((Read-Updates) -eq '1 1 -')
Check '-Restore turns driver downloads back on anyway' (((Run-Fix @('-Restore', '-Yes')) -eq 0) -and ((Read-Updates) -eq '- 1 -'))
$log = Get-Content (Join-Path $PSScriptRoot 'fix-windows-driver.log') -Raw
$log += Get-Content (Join-Path $PSScriptRoot 'undo-windows-driver.log') -Raw
Check 'the logs have no user or PC name' (($log -notmatch '(?m)^(Username|Machine)\s*:') -and ($log.Length -gt 100))

if ($script:Failed) {
    Write-Host "`n$($script:Failed) failed. From Windows' driver log:"
    Get-Content "$env:windir\INF\setupapi.dev.log" -Tail 600 | Out-Host
    exit 1
}
Write-Host "`nAll passed." -ForegroundColor Green
exit 0
