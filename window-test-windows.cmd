@echo off
rem Double-click: the live window three ways, 30 s each (it closes by itself), and how many data blocks each
rem loses: DirectX 12, DirectX 12 without vsync, Vulkan. Quad on R8, FPV_Snowcatcher closed; leave the
rem windows alone while they run. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
echo === 1 of 3: DirectX 12
set WGPU_BACKEND=dx12
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-dx12.log >nul
echo === 2 of 3: DirectX 12, no vsync
fpv-snowcatcher.exe live R8 --seconds 30 --no-vsync
copy /y fpv-snowcatcher.log window-test-dx12-novsync.log >nul
echo === 3 of 3: Vulkan
set WGPU_BACKEND=vulkan
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-vulkan.log >nul
set WGPU_BACKEND=
echo.
echo Logs: dist\FPV_Snowcatcher\window-test-*.log
findstr /c:"window test:" window-test-*.log
pause
