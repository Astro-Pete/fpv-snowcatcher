@echo off
rem Double-click: the live window four ways, 30 s each (it closes by itself), and how many data blocks each
rem loses: DirectX 12; DirectX 12 with the picture never drawn; OpenGL; Vulkan. Quad on R8, FPV_Snowcatcher
rem closed; leave the windows alone while they run. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
set FPV_RENDERER=
echo === 1 of 4: DirectX 12
set WGPU_BACKEND=dx12
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-dx12.log >nul
echo === 2 of 4: DirectX 12, picture not drawn (the window stays black)
fpv-snowcatcher.exe live R8 --seconds 30 --no-video
copy /y fpv-snowcatcher.log window-test-novideo.log >nul
echo === 3 of 4: OpenGL
set FPV_RENDERER=glow
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-opengl.log >nul
set FPV_RENDERER=
echo === 4 of 4: Vulkan
set WGPU_BACKEND=vulkan
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-vulkan.log >nul
set WGPU_BACKEND=
echo.
echo Results (also in dist\FPV_Snowcatcher\window-test-*.log):
findstr /c:"window test:" window-test-*.log
pause
