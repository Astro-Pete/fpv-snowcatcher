@echo off
rem Double-click: undoes fix-windows-driver (and Zadig or PlayRX): the adapter gets its Windows Wi-Fi driver back.
rem It shows what it will remove and asks first; Windows asks for administrator rights.
rem   undo-windows-driver.cmd -Id 2357:0116   only this adapter (its USB ID)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0fix-windows-driver.ps1" -Remove %*
