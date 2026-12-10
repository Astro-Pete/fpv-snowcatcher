@echo off
rem Double-click: streams from the adapter for 20 s with no window and nothing saved, and reports
rem dropped and stray data (a test of the USB link alone). Quad on R8. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
fpv-snowcatcher.exe record 5917 usb-test --seconds 20 --discard
echo.
echo The result is also in dist\FPV_Snowcatcher\fpv-snowcatcher.log
pause
