# FPV_Snowcatcher: keeps the adapter on the WinUSB driver.
#
# The app restarts the adapter every time it opens it (and moves it from USB 2 to USB 3, which Windows sees as a
# new device). Each time, Windows picks the highest-ranked driver for it. If Windows Update has installed a newer
# Realtek Wi-Fi driver for the adapter, that outranks the WinUSB driver from Zadig or PlayRX, and the app then
# reports "Windows is using its Wi-Fi driver for the adapter".
#
# This script, after asking:
#   1. stops Windows Update downloading drivers (for every device on this PC; undo with -Restore),
#   2. removes the Realtek Wi-Fi driver packages written for the adapter (only those naming its USB ID),
#   3. puts the adapter back on the WinUSB driver Zadig or PlayRX installed before,
#   4. shows which driver the adapter now has.
# It needs administrator rights: Windows asks once.
#
#   fix-windows-driver.cmd             (double-click) or: powershell -ExecutionPolicy Bypass -File fix-windows-driver.ps1
#   ... -Check     only shows the adapter's driver and the driver packages, changes nothing
#   ... -Restore   lets Windows Update download drivers again (the removed Realtek package can then come back)
#   ... -Yes       does not ask before changing anything
#   ... -Id 2357:0116   also an adapter that is not in the list below (its USB ID, from Find adapters in the app).
#                  Name only the adapter for this app, never the one this PC gets its internet from.

param([switch]$Check, [switch]$Restore, [switch]$Yes, [string]$Id = '')

$ErrorActionPreference = 'Stop'

function Finish([int]$code) {
    try { Stop-Transcript | Out-Null } catch { }
    Write-Host ''
    Read-Host 'Press Enter to close' | Out-Null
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

# The adapters FPV_Snowcatcher supports (crates/rtl8822b/src/adapters.rs)
$Ids = @('VID_0BDA&PID_B812', 'VID_2357&PID_0115', 'VID_2357&PID_012D', 'VID_2357&PID_0138', 'VID_2357&PID_0116')
if ($Id) {
    $p = $Id.ToUpper().Split(':')
    $Ids += ('VID_' + $p[0] + '&PID_' + $p[1])
}

$WuKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
$SearchKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching'
$WizardKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DriverSearching'

# A log of this run next to the script (to send with a question)
try { Start-Transcript -Path (Join-Path $PSScriptRoot 'fix-windows-driver.log') -Force | Out-Null } catch { }

function Get-Adapters {
    # every instance Windows knows, plugged in or not (USB 2 and USB 3 are separate instances, one per port)
    Get-PnpDevice -ErrorAction SilentlyContinue | Where-Object {
        $id = $_.InstanceId.ToUpper()
        $hit = $false
        foreach ($v in $Ids) {
            if ($id.StartsWith('USB\' + $v + '\')) { $hit = $true }
        }
        $hit
    }
}

function Get-Prop($dev, [string]$key) {
    try {
        (Get-PnpDeviceProperty -InstanceId $dev.InstanceId -KeyName $key -ErrorAction Stop).Data
    } catch {
        $null
    }
}

function Show-Adapters {
    $devs = @(Get-Adapters)
    if ($devs.Count -eq 0) {
        Write-Host 'No supported adapter has been plugged into this PC yet.'
        return
    }
    foreach ($d in $devs) {
        $svc = Get-Prop $d 'DEVPKEY_Device_Service'
        $inf = Get-Prop $d 'DEVPKEY_Device_DriverInfPath'
        $prov = Get-Prop $d 'DEVPKEY_Device_DriverProvider'
        if ($d.Present) { $state = 'plugged in' } else { $state = 'not plugged in' }
        if ($svc -and $svc.ToUpper() -eq 'WINUSB') { $verdict = 'WinUSB: OK for FPV_Snowcatcher' }
        elseif ($svc) { $verdict = 'NOT WinUSB: the app cannot use it like this' }
        else { $verdict = 'no driver yet' }
        Write-Host ('  ' + $d.InstanceId + '  (' + $state + ')')
        Write-Host ('      driver: ' + $svc + ', ' + $inf + ', ' + $prov + '  -> ' + $verdict)
    }
}

# The third-party driver packages (oem*.inf) that name one of the adapters' USB IDs. WinUSB ones (Zadig and
# PlayRX make them with libwdi) are kept; any other is a Wi-Fi driver competing with them.
function Get-Packages {
    $out = @()
    foreach ($f in @(Get-ChildItem (Join-Path $env:windir 'INF\oem*.inf') -ErrorAction SilentlyContinue)) {
        $text = Get-Content -LiteralPath $f.FullName -Raw -ErrorAction SilentlyContinue
        if (-not $text) { continue }
        $up = $text.ToUpper()
        $named = $false
        foreach ($v in $Ids) {
            if ($up.Contains($v)) { $named = $true }
        }
        if (-not $named) { continue }
        $prov = ''
        $m = [regex]::Match($text, '(?im)^\s*Provider\s*=\s*"?([^"\r\n]+)')
        if ($m.Success) { $prov = $m.Groups[1].Value.Trim() }
        $ver = ''
        $m = [regex]::Match($text, '(?im)^\s*DriverVer\s*=\s*([^\r\n;]+)')
        if ($m.Success) { $ver = $m.Groups[1].Value.Trim() }
        $out += [pscustomobject]@{
            Name     = $f.Name
            Path     = $f.FullName
            Provider = $prov
            Version  = $ver
            WinUsb   = ($up.Contains('LIBWDI') -or $up.Contains('WINUSB'))
        }
    }
    $out
}

function Show-Packages($pkgs) {
    if ($pkgs.Count -eq 0) {
        Write-Host '  (none)'
        return
    }
    foreach ($p in $pkgs) {
        if ($p.WinUsb) { $kind = 'WinUSB (Zadig / PlayRX)' } else { $kind = 'Wi-Fi driver' }
        Write-Host ('  ' + $p.Name + ': ' + $kind + ', provider ' + $p.Provider + ', version ' + $p.Version)
    }
}

Write-Host 'FPV_Snowcatcher: adapter driver check' -ForegroundColor Cyan
Write-Host ''

if ($Restore) {
    Remove-ItemProperty -Path $WuKey -Name 'ExcludeWUDriversInQualityUpdate' -ErrorAction SilentlyContinue
    Remove-ItemProperty -Path $WizardKey -Name 'DriverUpdateWizardWuSearchEnabled' -ErrorAction SilentlyContinue
    if (-not (Test-Path $SearchKey)) { New-Item -Path $SearchKey -Force | Out-Null }
    Set-ItemProperty -Path $SearchKey -Name 'SearchOrderConfig' -Value 1 -Type DWord
    Write-Host 'Windows Update may download drivers again.'
    Write-Host 'If it brings back the Realtek Wi-Fi driver for the adapter, run this script again (without -Restore).'
    Finish 0
}

Write-Host 'The adapter (each USB port, USB 2 and USB 3, is a separate entry to Windows):'
Show-Adapters
Write-Host ''
$pkgs = @(Get-Packages)
Write-Host 'Driver packages for the adapter in Windows'' driver store:'
Show-Packages $pkgs
$wifi = @($pkgs | Where-Object { -not $_.WinUsb })
$usb = @($pkgs | Where-Object { $_.WinUsb })
Write-Host ''

if ($Check) { Finish 0 }

Write-Host 'This will:'
Write-Host '  1. stop Windows Update downloading drivers, for every device on this PC'
Write-Host '     (new drivers then come only from installing them yourself; undo: run this with -Restore)'
if ($wifi.Count -gt 0) {
    Write-Host ('  2. remove the Wi-Fi driver package(s) above (' + (($wifi | ForEach-Object { $_.Name }) -join ', ') + '),')
    Write-Host '     so the adapter no longer works as a normal Wi-Fi card on this PC, only in FPV_Snowcatcher'
} else {
    Write-Host '  2. (no Wi-Fi driver package names the adapter: nothing to remove)'
}
if ($usb.Count -gt 0) {
    Write-Host '  3. put the adapter back on the WinUSB driver already installed'
} else {
    Write-Host '  3. (no WinUSB driver is installed for the adapter yet: you will need Zadig, see the end)'
}
Write-Host ''
if (-not $Yes) {
    $a = Read-Host 'Go ahead? (y/n)'
    if ($a -notmatch '^(y|yes)$') {
        Write-Host 'Nothing was changed.'
        Finish 1
    }
}

# 1. No drivers from Windows Update (the policy) and no automatic driver search (Device Installation Settings: No)
if (-not (Test-Path $WuKey)) { New-Item -Path $WuKey -Force | Out-Null }
Set-ItemProperty -Path $WuKey -Name 'ExcludeWUDriversInQualityUpdate' -Value 1 -Type DWord
if (-not (Test-Path $SearchKey)) { New-Item -Path $SearchKey -Force | Out-Null }
Set-ItemProperty -Path $SearchKey -Name 'SearchOrderConfig' -Value 0 -Type DWord
if (-not (Test-Path $WizardKey)) { New-Item -Path $WizardKey -Force | Out-Null }
Set-ItemProperty -Path $WizardKey -Name 'DriverUpdateWizardWuSearchEnabled' -Value 0 -Type DWord
Write-Host 'Windows Update no longer downloads drivers.'

# 2. Remove the Realtek Wi-Fi packages for the adapter
foreach ($p in $wifi) {
    Write-Host ('Removing ' + $p.Name + ' (' + $p.Provider + ' ' + $p.Version + ') ...')
    & pnputil.exe /delete-driver $p.Name /uninstall /force | Out-Host
    if ($LASTEXITCODE -ne 0) {
        Write-Host ('  pnputil could not remove ' + $p.Name + ' (exit code ' + $LASTEXITCODE + ').') -ForegroundColor Yellow
    }
}

# 3. WinUSB back on every plugged-in instance (a package is matched again when an instance next appears too)
foreach ($p in $usb) {
    Write-Host ('Installing ' + $p.Name + ' (WinUSB) for the adapter ...')
    & pnputil.exe /add-driver $p.Path /install | Out-Host
}
& pnputil.exe /scan-devices | Out-Null
Start-Sleep -Seconds 3

Write-Host ''
Write-Host 'The adapter now:'
Show-Adapters
$present = @(Get-Adapters | Where-Object { $_.Present })
$bad = @($present | Where-Object {
    $s = Get-Prop $_ 'DEVPKEY_Device_Service'
    -not ($s -and $s.ToUpper() -eq 'WINUSB')
})
Write-Host ''
if ($usb.Count -eq 0 -or $bad.Count -gt 0) {
    Write-Host 'Still not on WinUSB. With the adapter plugged in, run Zadig (https://zadig.akeo.ie):' -ForegroundColor Yellow
    Write-Host '  Options > List All Devices, pick the adapter, choose WinUSB, Replace Driver.'
    Write-Host '  Then start FPV_Snowcatcher; if it says the adapter switched to USB 3 with the Wi-Fi driver,'
    Write-Host '  run Zadig once more for it. With the Realtek package gone, Windows now keeps WinUSB.'
    Finish 1
}
if ($present.Count -eq 0) {
    Write-Host 'Done. Plug the adapter in and start FPV_Snowcatcher.'
} else {
    Write-Host 'Done: the adapter is on WinUSB. Start FPV_Snowcatcher.' -ForegroundColor Green
}
Finish 0
