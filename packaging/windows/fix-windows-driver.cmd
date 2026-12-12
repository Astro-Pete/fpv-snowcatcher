@echo off
rem Double-click: gives the adapter the WinUSB driver and keeps it there. Zadig is not needed.
rem It shows what it will do and asks first; Windows asks for administrator rights.
rem   fix-windows-driver.cmd -Check          only shows the adapters and their drivers
rem   fix-windows-driver.cmd -Id 2357:0116   this adapter (its USB ID), also if it is not plugged in now
rem   fix-windows-driver.cmd -Remove         undoes it: the adapter is a Wi-Fi adapter again
rem   fix-windows-driver.cmd -Restore        lets Windows Update download drivers again (the first version stopped it)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0fix-windows-driver.ps1" %*
