@echo off
rem Double-click: streams from the adapter with no window and nothing saved, and reports dropped and
rem stray data (a test of the USB link alone): 20 s with the direct WinUSB reads, then 20 s the old way.
rem Quad on R8, FPV_Snowcatcher closed. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
echo === direct WinUSB reads
set FPV_USB_READER=
fpv-snowcatcher.exe record 5917 usb-test --seconds 20 --discard
copy /y fpv-snowcatcher.log usb-test-direct.log >nul
echo.
echo === the old way (nusb)
set FPV_USB_READER=nusb
fpv-snowcatcher.exe record 5917 usb-test --seconds 20 --discard
copy /y fpv-snowcatcher.log usb-test-nusb.log >nul
set FPV_USB_READER=
echo.
echo Logs: dist\FPV_Snowcatcher\usb-test-direct.log and usb-test-nusb.log
pause
