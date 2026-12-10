@echo off
rem Double-click: tests how fast this PC decodes video (no adapter needed). Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
fpv-snowcatcher.exe bench
echo.
echo The result is also in dist\FPV_Snowcatcher\fpv-snowcatcher.log
pause
