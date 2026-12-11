@echo off
rem Double-click: the live picture three ways, 30 s each (each closes by itself), and how many data blocks each
rem loses: the app as it now is (drawn with Direct3D 11); the app with its old wgpu window (Vulkan); the plain
rem Direct3D 11 picture-only window. Quad on R8, FPV_Snowcatcher closed; leave the windows alone while they run.
rem Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
set FPV_RENDERER=
set WGPU_BACKEND=
echo === 1 of 3: the app (Direct3D 11)
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-d3d11-app.log >nul
echo === 2 of 3: the app with the old wgpu window (Vulkan)
set FPV_RENDERER=wgpu
fpv-snowcatcher.exe live R8 --seconds 30
set FPV_RENDERER=
copy /y fpv-snowcatcher.log window-test-wgpu.log >nul
echo === 3 of 3: plain Direct3D 11 window (picture only)
fpv-snowcatcher.exe d3d-test R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-d3d11.log >nul
echo.
echo Results (also in dist\FPV_Snowcatcher\window-test-*.log):
findstr /c:"window test:" window-test-d3d11-app.log window-test-wgpu.log window-test-d3d11.log
pause
