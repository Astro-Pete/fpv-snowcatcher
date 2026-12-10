@echo off
rem Double-click: runs the live engine (radio, demodulator, decoder) with no window for 20 s, then the USB
rem link alone for 20 s, and saves both logs: how many data blocks each loses, to compare with the live app.
rem Quad on R8, FPV_Snowcatcher closed. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
echo === live engine, no window (20 s)
fpv-snowcatcher.exe engine-test R8 --seconds 20
copy /y fpv-snowcatcher.log engine-test.log >nul
echo.
echo === USB link alone (20 s)
fpv-snowcatcher.exe record 5917 usb-test --seconds 20 --discard
copy /y fpv-snowcatcher.log usb-test-direct.log >nul
echo.
echo Logs: dist\FPV_Snowcatcher\engine-test.log and usb-test-direct.log
pause
