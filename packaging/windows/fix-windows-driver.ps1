# FPV_Snowcatcher: gives the adapter the WinUSB driver, and keeps it there. Zadig is not needed.
#
# Why the Wi-Fi driver kept coming back: the app moves the adapter from USB 2 to USB 3, and Windows then chooses a
# driver for it again. Realtek's Wi-Fi driver (the one built into Windows, netrtwlanu.inf of 2019, or a newer one from
# Windows Update) and Zadig's WinUSB match the adapter equally well, so the newer date wins, and Zadig's is dated 2012.
# The built-in one cannot be removed.
#
# This script makes a small WinUSB driver package for the one adapter you choose, with a better "feature score",
# which Windows compares before the date. So it wins every time, on every port, on USB 2 and USB 3. The driver itself
# is Windows' own winusb.sys: the package is only a text file (.inf) saying "use WinUSB for this USB ID".
#
# What it changes, after asking:
#   1. makes a one-off certificate on this PC, signs the package with it, and has Windows trust it only while the
#      package goes in (Windows takes no unsigned package); then the certificate and its key are deleted
#   2. adds the package and puts the adapter on it
#   3. makes Windows choose the adapter's driver afresh, to check that WinUSB now wins
# It removes no other driver and changes no Windows Update setting. The adapter stops working as Wi-Fi on this PC;
# undo-windows-driver.cmd undoes all of it. It needs administrator rights: Windows asks once.
#
#   fix-windows-driver.cmd      (double-click), or with:
#     -Check           only shows the adapters and their drivers, changes nothing
#     -Id 2357:0116    this adapter (its USB ID, from Find adapters in the app), also if it is not plugged in now
#     -Remove          the undo (or double-click undo-windows-driver.cmd): takes away every WinUSB package made for the
#                      adapter, Zadig's and PlayRX's too, so that Windows gives it its Wi-Fi driver again, and turns
#                      Windows Update's driver downloads back on if version 0.2 of this script turned them off
#     -Restore         only the Windows Update part, however it was turned off
#     -Yes             does not ask (never takes an adapter that this PC is connected through)

param([switch]$Check, [switch]$Remove, [switch]$Restore, [switch]$Yes, [string]$Id = '')

$ErrorActionPreference = 'Stop'

$LogFile = Join-Path $PSScriptRoot 'fix-windows-driver.log'
if ($Remove) { $LogFile = Join-Path $PSScriptRoot 'undo-windows-driver.log' }
$Provider = 'FPV_Snowcatcher'
$CertName = 'CN=FPV_Snowcatcher WinUSB setup (one-off)'
$InfDir = Join-Path $env:windir 'INF'

# Known RTL8812BU adapters (crates/rtl8822b/src/adapters.rs)
$Known = @{
    'VID_0BDA&PID_B812' = 'Realtek RTL8812BU adapter'
    'VID_2357&PID_0115' = 'TP-Link Archer T4U v3'
    'VID_2357&PID_012D' = 'TP-Link Archer T3U'
    'VID_2357&PID_0138' = 'TP-Link Archer T3U Plus'
    'VID_2357&PID_0116' = 'TP-Link Archer T5U Plus'
}

function Finish([int]$code) {
    try { Stop-Transcript | Out-Null } catch { }
    # the log is for sending with a question: without the user's and the PC's names
    try {
        $keep = @(Get-Content -LiteralPath $LogFile | Where-Object {
            $_ -notmatch '^(Username|RunAs User|Machine|Host Application|Configuration Name)\s*:'
        })
        Set-Content -LiteralPath $LogFile -Value $keep -Encoding UTF8
    } catch { }
    if (-not $Yes) {
        Write-Host ''
        Read-Host 'Press Enter to close' | Out-Null
    }
    exit $code
}

if ($Id -and ($Id -notmatch '^[0-9A-Fa-f]{4}:[0-9A-Fa-f]{4}$')) {
    Write-Host 'The ID after -Id must look like 2357:0116. Nothing was changed.'
    Finish 1
}

# Administrator rights: start again elevated (in a new window), passing the switches on
$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    $argList = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', ('"' + $PSCommandPath + '"'))
    if ($Check) { $argList += '-Check' }
    if ($Remove) { $argList += '-Remove' }
    if ($Restore) { $argList += '-Restore' }
    if ($Yes) { $argList += '-Yes' }
    if ($Id) { $argList += @('-Id', $Id) }
    try {
        Start-Process -FilePath 'powershell.exe' -Verb RunAs -ArgumentList $argList | Out-Null
    } catch {
        Write-Host 'Administrator rights were not given, so nothing was changed.'
        Finish 1
    }
    exit 0
}

# A log of this run next to the script (to send with a question)
try { Start-Transcript -Path $LogFile -Force | Out-Null } catch { }

function Get-Prop([string]$instance, [string]$key) {
    try { (Get-PnpDeviceProperty -InstanceId $instance -KeyName $key -ErrorAction Stop).Data } catch { $null }
}

# The plugged-in USB devices that are, or may be, the adapter. Key: what the package must name, "VID_2357&PID_0116",
# or with "&MI_02" for an adapter that shares its plug with Bluetooth.
function Get-Adapters {
    $net = @(Get-NetAdapter -ErrorAction SilentlyContinue)
    foreach ($d in @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue)) {
        if ($d.InstanceId.ToUpper() -notmatch '^USB\\((VID_[0-9A-F]{4}&PID_[0-9A-F]{4})(&MI_[0-9A-F]{2})?)\\') { continue }
        $key = $Matches[1]
        $usb = $Matches[2]
        $svc = [string](Get-Prop $d.InstanceId 'DEVPKEY_Device_Service')
        if ($svc -eq 'usbccgp') { continue } # (the parent of a combined device: its parts are listed themselves)
        $asked = $Id -and ($usb -eq ('VID_' + $Id.ToUpper().Replace(':', '&PID_')))
        $isKnown = $Known.ContainsKey($usb) -and ($d.Class -ne 'Bluetooth')
        # else only network adapters; not wired ones
        $isWifi = ($d.Class -eq 'Net') -and (($d.FriendlyName -match 'wireless|wi-?fi|wlan|802\.11') -or ($d.FriendlyName -notmatch 'ethernet|gbe|\blan\b'))
        if (-not ($asked -or $isKnown -or $isWifi)) { continue }
        if ($Id -and -not $asked) { continue }
        $name = $d.FriendlyName
        if ($Known.ContainsKey($usb)) { $name = $Known[$usb] }
        $n = $net | Where-Object { $_.PnPDeviceID -eq $d.InstanceId } | Select-Object -First 1
        [pscustomobject]@{
            Key       = $key
            Name      = $name
            Known     = [bool]($Known.ContainsKey($usb))
            Instance  = $d.InstanceId
            Service   = $svc
            Inf       = [string](Get-Prop $d.InstanceId 'DEVPKEY_Device_DriverInfPath')
            Provider  = [string](Get-Prop $d.InstanceId 'DEVPKEY_Device_DriverProvider')
            Connected = [bool]($n -and $n.Status -eq 'Up')
        }
    }
}

function Show-Adapter($a, [string]$number) {
    $vp = $a.Key -replace 'VID_([0-9A-F]{4})&PID_([0-9A-F]{4})', '$1:$2'
    Write-Host ('  ' + $number + $a.Name + '  (' + $vp.ToLower() + ')')
    if ($a.Service -eq 'WinUSB') {
        $by = 'Zadig or PlayRX: Windows may go back to the Wi-Fi driver'
        if ($a.Provider -like ($Provider + '*')) { $by = 'set up by this script' }
        Write-Host ('      WinUSB, ' + $a.Inf + ' (' + $by + ')')
    } elseif ($a.Service) {
        Write-Host ('      Wi-Fi driver: ' + $a.Service + ', ' + $a.Inf + ', ' + $a.Provider)
    } else {
        Write-Host '      no driver yet'
    }
    if ($a.Connected) {
        Write-Host '      THIS PC IS CONNECTED TO A NETWORK THROUGH THIS ADAPTER' -ForegroundColor Yellow
    }
}

# The driver packages on this PC that name an adapter: added ones (oem*.inf) and the ones that came with Windows
function Get-Packages([string]$key) {
    $files = @(Get-ChildItem (Join-Path $InfDir 'oem*.inf') -ErrorAction SilentlyContinue)
    $files += @(Get-ChildItem (Join-Path $InfDir 'net*.inf') -ErrorAction SilentlyContinue)
    foreach ($f in $files) {
        try { $text = [IO.File]::ReadAllText($f.FullName) } catch { continue }
        if ($text.IndexOf($key, [StringComparison]::OrdinalIgnoreCase) -lt 0) { continue }
        $p = ''
        $m = [regex]::Match($text, '(?im)^\s*Provider\s*=\s*"?([^"\r\n;]+)')
        if ($m.Success) { $p = $m.Groups[1].Value.Trim() }
        if ($f.Name -notlike 'oem*') { $p = 'built into Windows' }
        $v = ''
        $m = [regex]::Match($text, '(?im)^\s*DriverVer\s*=\s*([^\r\n;]+)')
        if ($m.Success) { $v = $m.Groups[1].Value.Trim() }
        $kind = 'Wi-Fi driver'
        if ($text -match '(?i)winusb') { $kind = 'WinUSB' }
        [pscustomobject]@{ Name = $f.Name; Kind = $kind; Provider = $p; Version = $v }
    }
}

function Show-Packages([string]$key) {
    Write-Host ('Drivers on this PC that name ' + $key + ':')
    $all = @(Get-Packages $key)
    if ($all.Count -eq 0) { Write-Host '  (none)' }
    foreach ($p in $all) {
        Write-Host ('  ' + $p.Name + ': ' + $p.Kind + ', ' + $p.Provider + ', ' + $p.Version)
    }
}

# Runs pnputil; 259 (no device needed it) and 3010 (restart wanted) are not failures
function Invoke-PnpUtil([string[]]$list) {
    & pnputil.exe @list | Out-Host
    $script:PnpCode = $LASTEXITCODE
    ($LASTEXITCODE -eq 0) -or ($LASTEXITCODE -eq 259) -or ($LASTEXITCODE -eq 3010)
}

function Wait-Driver([string]$instance, [int]$seconds) {
    $end = (Get-Date).AddSeconds($seconds)
    $svc = ''
    while ((Get-Date) -lt $end) {
        Start-Sleep -Milliseconds 700
        $svc = [string](Get-Prop $instance 'DEVPKEY_Device_Service')
        $inf = [string](Get-Prop $instance 'DEVPKEY_Device_DriverInfPath')
        $d = Get-PnpDevice -InstanceId $instance -ErrorAction SilentlyContinue
        if ($d -and $d.Present -and $svc -and $inf) { break }
    }
    $svc
}

# This script's own packages (all, or the ones for one adapter)
function Get-OwnPackages([string]$key) {
    foreach ($f in @(Get-ChildItem (Join-Path $InfDir 'oem*.inf') -ErrorAction SilentlyContinue)) {
        try { $text = [IO.File]::ReadAllText($f.FullName) } catch { continue }
        if ($text -notmatch '(?im)^\s*CatalogFile\s*=\s*fpv_winusb_') { continue }
        if ($key -and ($text.IndexOf('USB\' + $key, [StringComparison]::OrdinalIgnoreCase) -lt 0)) { continue }
        $f.Name
    }
}

# Trusts the one-off certificate, or stops trusting it
function Edit-Trust($cert, [string]$action) {
    foreach ($name in 'Root', 'TrustedPublisher') {
        $store = New-Object Security.Cryptography.X509Certificates.X509Store($name, 'LocalMachine')
        $store.Open('ReadWrite')
        try { if ($action -eq 'Add') { $store.Add($cert) } else { $store.Remove($cert) } } finally { $store.Close() }
    }
}

# Makes the package for one adapter, signs it and installs it. True if Windows took it.
function Install-Package([string]$key, [string]$name) {
    $work = Join-Path $env:windir ('Temp\fpv-winusb-' + [guid]::NewGuid().ToString('N'))
    $pkg = Join-Path $work 'package'
    New-Item -ItemType Directory -Path $pkg -Force | Out-Null
    try {
        $base = 'fpv_winusb_' + ($key -replace '[^0-9A-Za-z]', '_').ToLower()
        # (yesterday: a date in the future, in another time zone, would be refused)
        $date = (Get-Date).AddDays(-1).ToString('MM/dd/yyyy', [Globalization.CultureInfo]::InvariantCulture)
        $safe = ($name -replace '[^0-9A-Za-z .,()+/-]', '').Trim()
        $inf = @"
; WinUSB for one USB adapter, made on this PC by FPV_Snowcatcher's fix-windows-driver.
; FeatureScore puts it before drivers that match the adapter equally well (the default is FF; lower is better).
[Version]
Signature   = "`$Windows NT`$"
Class       = USBDevice
ClassGuid   = {88BAE032-5A81-49f0-BC3D-A4FF138216D6}
Provider    = "$Provider"
CatalogFile = $base.cat
DriverVer   = $date,10.0.0.1
PnpLockdown = 1

[Manufacturer]
"$Provider" = Adapter,NTamd64,NTarm64

[Adapter.NTamd64]
"$safe (WinUSB, for FPV_Snowcatcher)" = USB_Install, USB\$key

[Adapter.NTarm64]
"$safe (WinUSB, for FPV_Snowcatcher)" = USB_Install, USB\$key

[USB_Install]
Include      = winusb.inf
Needs        = WINUSB.NT
FeatureScore = 10

[USB_Install.Services]
Include = winusb.inf
Needs   = WINUSB.NT.Services

[USB_Install.HW]
AddReg = Dev_AddReg

[Dev_AddReg]
HKR,,DeviceInterfaceGUIDs,0x10000,"{5C0D0C5E-6C0B-4E0B-9C9A-2B7A0F8812B0}"
"@
        $infPath = Join-Path $pkg ($base + '.inf')
        [IO.File]::WriteAllText($infPath, (($inf -replace "`r`n", "`n") -replace "`n", "`r`n"), [Text.Encoding]::ASCII)

        # the catalog (the package's fingerprint), made beside the folder so it does not list itself
        $cat = Join-Path $work ($base + '.cat')
        New-FileCatalog -Path $pkg -CatalogFilePath $cat -CatalogVersion 2.0 | Out-Null

        $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $CertName -CertStoreLocation 'Cert:\LocalMachine\My' `
            -KeyExportPolicy NonExportable -KeyLength 2048 -HashAlgorithm SHA256 -NotAfter (Get-Date).AddYears(2)
        $public = New-Object Security.Cryptography.X509Certificates.X509Certificate2(, $cert.RawData)
        try {
            Edit-Trust $public 'Add'
            $sig = Set-AuthenticodeSignature -FilePath $cat -Certificate $cert -HashAlgorithm SHA256
            if ($sig.Status -ne 'Valid') { throw ('signing the package failed: ' + $sig.StatusMessage) }
            Copy-Item -LiteralPath $cat -Destination $pkg
            Invoke-PnpUtil @('/add-driver', $infPath, '/install')
        } finally {
            # the certificate has done its only job
            Edit-Trust $public 'Remove'
            Remove-Item -LiteralPath ('Cert:\LocalMachine\My\' + $cert.Thumbprint) -DeleteKey
            if (Get-OneOffCerts) { Write-Host 'Warning: the one-off certificate could not be deleted.' -ForegroundColor Yellow }
        }
    } finally {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

function Get-OneOffCerts {
    foreach ($s in 'My', 'Root', 'TrustedPublisher') {
        Get-ChildItem ('Cert:\LocalMachine\' + $s) | Where-Object { $_.Subject -eq $CertName }
    }
}

function Get-Key([string]$inf) {
    $m = [regex]::Match([IO.File]::ReadAllText((Join-Path $InfDir $inf)), '(?i)VID_[0-9A-F]{4}&PID_[0-9A-F]{4}(&MI_[0-9A-F]{2})?')
    $m.Value.ToUpper()
}

# The three Windows Update settings that version 0.2 of this script changed, to stop driver downloads
$WuKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
$WizardKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DriverSearching'
$SearchKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching'

function Get-Value([string]$path, [string]$name) {
    $k = Get-Item -LiteralPath $path -ErrorAction SilentlyContinue
    if ($k) { $k.GetValue($name) }
}

# 'ours' if all three are as version 0.2 left them, 'other' if driver downloads are off some other way, else ''
function Get-UpdatesOff {
    $a = (Get-Value $WuKey 'ExcludeWUDriversInQualityUpdate') -eq 1
    $b = (Get-Value $SearchKey 'SearchOrderConfig') -eq 0
    $c = (Get-Value $WizardKey 'DriverUpdateWizardWuSearchEnabled') -eq 0
    if ($a -and $b -and $c) { 'ours' } elseif ($a -or $b -or $c) { 'other' } else { '' }
}

# Back to how Windows comes: no policy, and automatic driver search on
function Restore-Updates {
    Remove-ItemProperty -Path $WuKey -Name 'ExcludeWUDriversInQualityUpdate' -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $WizardKey -Name 'DriverUpdateWizardWuSearchEnabled' -ErrorAction SilentlyContinue
    foreach ($path in $WuKey, $WizardKey) {
        $k = Get-Item -LiteralPath $path -ErrorAction SilentlyContinue
        if ($k -and $k.ValueCount -eq 0 -and $k.SubKeyCount -eq 0) { Remove-Item -LiteralPath $path }
    }
    if (-not (Test-Path $SearchKey)) { New-Item -Path $SearchKey -Force | Out-Null }
    Set-ItemProperty -Path $SearchKey -Name 'SearchOrderConfig' -Value 1 -Type DWord
    Write-Host 'Windows Update downloads drivers again, as it does normally.'
}

# The undo: everything this script ever changed, this version or 0.2, in one go. Returns the exit code.
#   - Windows Update's driver downloads back on, if version 0.2 turned them off
#   - every WinUSB package made for the adapter taken away (this script's, and Zadig's and PlayRX's, or the adapter
#     would stay on those), so that Windows goes back to its own driver
#   - a one-off certificate, if a run was cut short before it was deleted
function Undo-All {
    $keys = @(Get-OwnPackages '' | ForEach-Object { Get-Key $_ })
    if ($Id) {
        $base = 'VID_' + $Id.ToUpper().Replace(':', '&PID_')
        $keys = @($keys | Where-Object { $_ -like ($base + '*') }) + $base
    } else {
        $keys += @($Known.Keys)
        $keys += @(Get-Adapters | Where-Object { $_.Service -eq 'WinUSB' } | ForEach-Object { $_.Key })
    }
    $jobs = @()
    $listed = @()
    foreach ($key in @($keys | Where-Object { $_ } | Select-Object -Unique)) {
        $own = @(Get-OwnPackages $key)
        $gone = @(Get-Packages $key | Where-Object {
            ($_.Name -like 'oem*') -and ($listed -notcontains $_.Name) -and (($own -contains $_.Name) -or ($_.Provider -eq 'libwdi'))
        })
        if ($gone.Count -eq 0) { continue }
        $listed += @($gone | ForEach-Object { $_.Name })
        $name = 'USB adapter ' + $key
        if ($Known.ContainsKey($key)) { $name = $Known[$key] }
        $jobs += [pscustomobject]@{ Key = $key; Name = $name; Gone = $gone }
    }
    $updates = Get-UpdatesOff
    $certs = @(Get-OneOffCerts)

    if ($updates -eq 'other') {
        Write-Host 'Driver downloads from Windows Update are limited on this PC, but not the way this script did it, so that'
        Write-Host 'is left alone. To turn them on anyway: fix-windows-driver.cmd -Restore'
        Write-Host ''
    }
    if ($jobs.Count -eq 0 -and $updates -ne 'ours' -and $certs.Count -eq 0) {
        Write-Host 'Nothing to undo: no adapter has a WinUSB driver from this script, Zadig or PlayRX.' -ForegroundColor Green
        return 0
    }

    Write-Host 'This will put Windows back to how it was:'
    if ($updates -eq 'ours') {
        Write-Host '  - Windows Update may download drivers again (version 0.2 of this script turned that off)'
    }
    foreach ($job in $jobs) {
        Write-Host ('  - ' + $job.Name + ' becomes a normal Wi-Fi adapter again. Its WinUSB driver is removed:')
        foreach ($g in $job.Gone) {
            $by = 'this script'
            if ($g.Provider -eq 'libwdi') { $by = 'Zadig or PlayRX' }
            Write-Host ('      ' + $g.Name + ', from ' + $by)
        }
    }
    if ($certs.Count -gt 0) { Write-Host '  - the one-off certificate left by a run that was cut short is deleted' }
    if ($jobs.Count -gt 0) { Write-Host 'FPV_Snowcatcher cannot use the adapter after this, until you run fix-windows-driver.cmd again.' }
    Write-Host ''
    if (-not $Yes) {
        if ((Read-Host 'Go ahead? (y/n)') -notmatch '^(y|yes)$') {
            Write-Host 'Nothing was changed.'
            return 1
        }
    }

    $code = 0
    # first, so that Windows can look for a driver online when the adapter loses WinUSB
    if ($updates -eq 'ours') { Restore-Updates }
    foreach ($c in $certs) {
        if ($c.HasPrivateKey) { Remove-Item -LiteralPath $c.PSPath -DeleteKey } else { Remove-Item -LiteralPath $c.PSPath }
    }
    foreach ($job in $jobs) {
        foreach ($g in $job.Gone) {
            Write-Host ('Removing ' + $g.Name + ' ...')
            if (-not (Invoke-PnpUtil @('/delete-driver', $g.Name, '/uninstall', '/force'))) {
                Write-Host ('  pnputil could not remove it (exit code ' + $PnpCode + ').') -ForegroundColor Yellow
                $code = 1
            }
        }
    }
    if ($jobs.Count -gt 0) { [void](Invoke-PnpUtil @('/scan-devices')) }
    Write-Host ''
    foreach ($job in $jobs) {
        $dev = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object {
            $_.InstanceId.ToUpper().StartsWith('USB\' + $job.Key + '\')
        }) | Select-Object -First 1
        if (-not $dev) {
            Write-Host ($job.Name + ': next time you plug it in, Windows chooses its own driver.') -ForegroundColor Green
            continue
        }
        $svc = Wait-Driver $dev.InstanceId 25
        if ($svc -eq 'WinUSB') {
            Write-Host ($job.Name + ' still has a WinUSB driver. Unplug it, plug it in again, and run this once more.') -ForegroundColor Yellow
            $code = 1
        } elseif ($svc) {
            $inf = [string](Get-Prop $dev.InstanceId 'DEVPKEY_Device_DriverInfPath')
            Write-Host ($job.Name + ' has its Wi-Fi driver again: ' + $svc + ', ' + $inf) -ForegroundColor Green
        } else {
            Write-Host ($job.Name + ': WinUSB is gone, but this PC has no Wi-Fi driver for it at the moment.') -ForegroundColor Yellow
            Write-Host '  Settings > Windows Update > Check for updates (look under Optional updates too), or install the one'
            Write-Host '  from the adapter maker''s website.'
        }
    }
    Write-Host ''
    if ($code -eq 0) { Write-Host 'Done: everything is undone.' -ForegroundColor Green }
    $code
}

Write-Host 'FPV_Snowcatcher: WinUSB driver for the adapter' -ForegroundColor Cyan
Write-Host ('Windows ' + [Environment]::OSVersion.Version)
Write-Host ''

if ($Restore) {
    Restore-Updates
    if (-not $Remove) { Finish 0 }
}

if ($Remove) {
    $result = @(Undo-All)[-1]
    Finish $result
}

$found = @(Get-Adapters)
if ($found.Count -gt 0) {
    Write-Host 'USB Wi-Fi adapters plugged in:'
    for ($i = 0; $i -lt $found.Count; $i++) { Show-Adapter $found[$i] ('[' + ($i + 1) + '] ') }
    Write-Host ''
}

if ($Check) {
    if ($found.Count -eq 0) { Write-Host 'No USB Wi-Fi adapter is plugged in.' }
    foreach ($k in @($found | ForEach-Object { $_.Key } | Select-Object -Unique)) { Show-Packages $k }
    Finish 0
}

# Which one
$target = $null
if ($found.Count -eq 0) {
    if (-not $Id) {
        Write-Host 'No USB Wi-Fi adapter is plugged in. Plug it in, then run this again.' -ForegroundColor Yellow
        Finish 1
    }
    $key = 'VID_' + $Id.ToUpper().Replace(':', '&PID_')
    $name = 'USB adapter ' + $Id.ToLower()
    if ($Known.ContainsKey($key)) { $name = $Known[$key] }
    Write-Host ($name + ' is not plugged in: the driver will be ready for when it is.')
} else {
    $sure = @($found | Where-Object { $_.Known -and -not $_.Connected })
    if ($Id) { $sure = $found }
    if ($sure.Count -eq 1) {
        $target = $sure[0]
    } elseif ($Yes) {
        Write-Host 'Cannot tell which adapter to use: name it with -Id. Nothing was changed.' -ForegroundColor Yellow
        Finish 1
    } else {
        Write-Host 'Choose the adapter for FPV_Snowcatcher: one with an RTL8812BU chip, NOT the one this PC uses for Wi-Fi.'
        $c = Read-Host ('Its number (1-' + $found.Count + '), or Enter to stop')
        if ($c -notmatch '^\d{1,3}$' -or [int]$c -lt 1 -or [int]$c -gt $found.Count) {
            Write-Host 'Nothing was changed.'
            Finish 1
        }
        $target = $found[[int]$c - 1]
    }
    $key = $target.Key
    $name = $target.Name
}

if ($target -and $target.Connected) {
    Write-Host ''
    Write-Host ($name + ' is connected to a network now. With WinUSB it stops being a Wi-Fi adapter,') -ForegroundColor Yellow
    Write-Host 'and this PC may lose its internet connection.' -ForegroundColor Yellow
    if ($Yes) { Write-Host 'Nothing was changed.'; Finish 1 }
    if ((Read-Host 'Type WIFI to use it anyway, or press Enter to stop') -cne 'WIFI') {
        Write-Host 'Nothing was changed.'
        Finish 1
    }
}

Show-Packages $key
Write-Host ''
Write-Host ('This will give ' + $name + ' the WinUSB driver, so that Windows keeps it there:')
Write-Host '  - a small driver package for this adapter only, using Windows'' own WinUSB driver'
Write-Host '  - a one-off certificate to sign it, trusted only while it is installed, then deleted'
Write-Host 'The adapter stops working as Wi-Fi on this PC. To undo: double-click undo-windows-driver.cmd'
Write-Host ''
if (-not $Yes) {
    if ((Read-Host 'Go ahead? (y/n)') -notmatch '^(y|yes)$') {
        Write-Host 'Nothing was changed.'
        Finish 1
    }
}

$ok = $false
try {
    foreach ($o in @(Get-OwnPackages $key)) {
        Write-Host ('Replacing ' + $o + ' from an earlier run ...')
        Invoke-PnpUtil @('/delete-driver', $o, '/uninstall', '/force') | Out-Null
    }
    $ok = Install-Package $key $name
    if (-not $ok) { Write-Host ('Windows did not take the package (exit code ' + $PnpCode + ').') -ForegroundColor Yellow }
} catch {
    Write-Host ('Failed: ' + $_.Exception.Message) -ForegroundColor Red
}

if ($ok -and -not $target) {
    Write-Host ''
    Write-Host 'Done: plug the adapter in and start FPV_Snowcatcher.' -ForegroundColor Green
    Finish 0
}

if ($ok) {
    # As if it had just been plugged in: Windows chooses the driver afresh, which is what used to go wrong
    Write-Host ''
    Write-Host 'Checking that Windows keeps it: choosing the driver afresh ...'
    [void](Invoke-PnpUtil @('/remove-device', $target.Instance))
    [void](Invoke-PnpUtil @('/scan-devices'))
    $svc = Wait-Driver $target.Instance 25
    $inf = [string](Get-Prop $target.Instance 'DEVPKEY_Device_DriverInfPath')
    $own = @(Get-OwnPackages $key)
    Write-Host ('The adapter now: ' + $svc + ', ' + $inf)
    if ($svc -eq 'WinUSB' -and $own -contains $inf) {
        Write-Host ''
        Write-Host 'Done: the adapter is on WinUSB and stays there.' -ForegroundColor Green
        Write-Host 'Now unplug it, wait 10 seconds, plug it into a USB 3 port and start FPV_Snowcatcher.' -ForegroundColor Green
        Finish 0
    }
    if (-not $svc) {
        Write-Host ''
        Write-Host 'The driver is installed, but the adapter has not come back by itself.' -ForegroundColor Yellow
        Write-Host 'Unplug it, wait five seconds, plug it in again, and run: fix-windows-driver.cmd -Check'
        Finish 1
    }
}

Write-Host ''
Write-Host 'That did not work. Please send fix-windows-driver.log (next to this script) with your question.' -ForegroundColor Yellow
# what Windows itself says about how it chose, for the log
try {
    Write-Host 'From Windows'' own driver log:'
    Get-Content (Join-Path $InfDir 'setupapi.dev.log') -Tail 4000 |
        Select-String -SimpleMatch -Pattern $key, 'fpv_winusb', 'Rank', 'Driver Node', 'Selected', '!!!', 'Catalog' |
        Select-Object -Last 80 | ForEach-Object { Write-Host ('  ' + $_.Line.Trim()) }
} catch { }
Finish 1
