@echo off
rem Double-click: the live window two ways, 30 s each (it closes by itself), and how many data blocks each loses:
rem normal (Vulkan), and with the picture never drawn. Quad on R8, FPV_Snowcatcher closed; leave the windows
rem alone while they run. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
set FPV_RENDERER=
set WGPU_BACKEND=
echo === 1 of 2: normal
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-normal.log >nul
echo === 2 of 2: picture not drawn (the window stays black)
fpv-snowcatcher.exe live R8 --seconds 30 --no-video
copy /y fpv-snowcatcher.log window-test-novideo.log >nul
echo.
echo Results (also in dist\FPV_Snowcatcher\window-test-*.log):
findstr /c:"window test:" window-test-normal.log window-test-novideo.log
pause
