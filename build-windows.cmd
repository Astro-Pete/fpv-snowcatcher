@echo off
rem Double-click this file to build FPV_Snowcatcher on Windows (it runs scripts\build-windows.ps1).
cd /d "%~dp0"
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\build-windows.ps1"
if errorlevel 1 (
  echo.
  echo BUILD FAILED - see the messages above.
) else (
  echo.
  echo Built. Next: double-click dist\FPV_Snowcatcher\fpv-snowcatcher.exe
  start "" explorer "%~dp0dist\FPV_Snowcatcher"
)
echo.
pause
