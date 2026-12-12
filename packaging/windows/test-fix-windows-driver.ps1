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
using System.Runtime.InteropServices;
using System.Threading;
public static class SwDev {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Info {
        public uint cbSize;
        [MarshalAs(UnmanagedType.LPWStr)] public string instance;
        public IntPtr hardwareIds;
        public IntPtr compatibleIds;
        public IntPtr container;
        public uint caps;
        [MarshalAs(UnmanagedType.LPWStr)] public string description;
        [MarshalAs(UnmanagedType.LPWStr)] public string location;
        public IntPtr security;
    }
    [UnmanagedFunctionPointer(CallingConvention.StdCall, CharSet = CharSet.Unicode)]
    delegate void Created(IntPtr dev, int hr, IntPtr ctx, [MarshalAs(UnmanagedType.LPWStr)] string id);
    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    static extern int SwDeviceCreate(string enumerator, string parent, ref Info info, uint n, IntPtr props, Created cb, IntPtr ctx, out IntPtr dev);
    [DllImport("cfgmgr32.dll")]
    static extern void SwDeviceClose(IntPtr dev);
    public static IntPtr Handle;
    static Created keep;
    public static string Make(string name, string hardwareId) {
        var done = new ManualResetEvent(false);
        string made = null; int result = 0;
        var i = new Info();
        i.cbSize = (uint)Marshal.SizeOf(typeof(Info));
        i.instance = name;
        i.hardwareIds = Marshal.StringToHGlobalUni(hardwareId + "\0\0");
        i.caps = 0x8 | 0x2 | 0x1;
        i.description = "FPV_Snowcatcher test device";
        keep = (d, hr, c, id) => { result = hr; made = id; done.Set(); };
        int r = SwDeviceCreate("FPVTEST", "HTREE\\ROOT\\0", ref i, 0, IntPtr.Zero, keep, IntPtr.Zero, out Handle);
        if (r < 0) throw new Exception("SwDeviceCreate: 0x" + r.ToString("x8"));
        if (!done.WaitOne(60000)) throw new Exception("the test device did not appear");
        if (result < 0) throw new Exception("test device: 0x" + result.ToString("x8"));
        return made;
    }
    public static void Close() { if (Handle != IntPtr.Zero) { SwDeviceClose(Handle); Handle = IntPtr.Zero; } }
}
"@

# Plugs in a new stand-in adapter and returns the provider of the driver Windows gave it
function Chosen([string]$name) {
    $id = [SwDev]::Make($name, "USB\$Key")
    $p = $null
    for ($i = 0; $i -lt 60 -and -not $p; $i++) {
        Start-Sleep -Milliseconds 500
        $p = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_DriverProvider' -ErrorAction SilentlyContinue).Data
    }
    $inf = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_DriverInfPath' -ErrorAction SilentlyContinue).Data
    $rank = (Get-PnpDeviceProperty -InstanceId $id -KeyName 'DEVPKEY_Device_DriverRank' -ErrorAction SilentlyContinue).Data
    Write-Host ("      $name ($id): $p, $inf, rank " + ('0x{0:x8}' -f $rank))
    [SwDev]::Close()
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

# undo
[void](Run-Fix @('-Remove', '-Yes'))
Check '-Remove takes away the package' ((Own-Packages).Count -eq 0)
Check 'after -Remove the other driver is used again' ((Chosen 'a5') -ne 'FPV_Snowcatcher')
$log = Get-Content (Join-Path $PSScriptRoot 'fix-windows-driver.log') -Raw
Check 'the log has no user or PC name' (($log -notmatch '(?m)^(Username|Machine)\s*:') -and ($log.Length -gt 100))

if ($script:Failed) {
    Write-Host "`n$($script:Failed) failed. From Windows' driver log:"
    Get-Content "$env:windir\INF\setupapi.dev.log" -Tail 600 | Out-Host
    exit 1
}
Write-Host "`nAll passed." -ForegroundColor Green
exit 0
