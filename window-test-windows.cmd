@echo off
rem Double-click: the live window four ways, 30 s each (it closes by itself), and how many data blocks each
rem loses: Vulkan (the default now); Vulkan sending half the picture data; Vulkan sending the picture 30 times a
rem second; Vulkan with the picture never drawn. Quad on R8 with a fan on it, FPV_Snowcatcher closed; leave the
rem windows alone while they run. Run build-windows.cmd first.
cd /d "%~dp0dist\FPV_Snowcatcher"
set FPV_RENDERER=
set WGPU_BACKEND=vulkan
echo === 1 of 4: Vulkan
fpv-snowcatcher.exe live R8 --seconds 30
copy /y fpv-snowcatcher.log window-test-vulkan.log >nul
echo === 2 of 4: Vulkan, half the picture data
fpv-snowcatcher.exe live R8 --seconds 30 --half
copy /y fpv-snowcatcher.log window-test-half.log >nul
echo === 3 of 4: Vulkan, picture sent 30 times a second
fpv-snowcatcher.exe live R8 --seconds 30 --video-fps 30
copy /y fpv-snowcatcher.log window-test-30fps.log >nul
echo === 4 of 4: Vulkan, picture not drawn (the window stays black)
fpv-snowcatcher.exe live R8 --seconds 30 --no-video
copy /y fpv-snowcatcher.log window-test-novideo.log >nul
set WGPU_BACKEND=
echo.
echo Results (also in dist\FPV_Snowcatcher\window-test-*.log):
findstr /c:"window test:" window-test-vulkan.log window-test-half.log window-test-30fps.log window-test-novideo.log
pause
