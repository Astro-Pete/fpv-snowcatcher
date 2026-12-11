@echo off
rem Double-click: the live picture three ways, 30 s each (each closes by itself), and how many data blocks each
rem loses: the normal window; a plain Direct3D 11 window drawn the way PlayRX draws; the normal window with the
rem picture never drawn. Quad on R8, FPV_Snowcatcher closed; leave the windows alone while they run.
rem Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
set FPV_RENDERER=
set WGPU_BACKEND=
echo === 1 of 3: normal window
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-normal.log >nul
echo === 2 of 3: Direct3D 11 window (picture only)
fpv-snowcatcher.exe d3d-test R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-d3d11.log >nul
echo === 3 of 3: normal window, picture not drawn (the window stays black)
fpv-snowcatcher.exe live R8 --seconds 30 --no-video
copy /y fpv-snowcatcher.log window-test-novideo.log >nul
echo.
echo Results (also in dist\FPV_Snowcatcher\window-test-*.log):
findstr /c:"window test:" window-test-normal.log window-test-d3d11.log window-test-novideo.log
pause
