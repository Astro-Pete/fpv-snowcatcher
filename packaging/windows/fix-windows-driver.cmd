@echo off
rem Double-click: keeps the adapter on the WinUSB driver when Windows keeps putting its Wi-Fi driver back.
rem It explains what it will change and asks first; Windows asks for administrator rights.
rem   fix-windows-driver.cmd -Check     only shows the adapter's driver
rem   fix-windows-driver.cmd -Id 2357:0116   also an adapter the script does not list (its USB ID)
rem   fix-windows-driver.cmd -Restore   lets Windows Update download drivers again
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0fix-windows-driver.ps1" %*
