@echo off
setlocal
if exist "%~dp0Viewer-35-Release\aurora-viewer.exe" goto trace
echo Run Build Release.cmd first.
pause
exit /b 1
:trace
set "RUST_LOG=info,wgpu_core=warn,wgpu_hal=warn,naga=warn,reqwest=warn,symphonia=warn,pulseaudio=off,zbus=warn,aurora_viewer::cache::scene_preview=debug,aurora_viewer::build::arrange_restore=debug,aurora_viewer::build::object_placer::prepare=debug,aurora_viewer::build::object_placer::publish=debug,aurora_viewer::scene::arrange_preview=debug"
start "Scene Builder timing trace" /D "%~dp0Viewer-35-Release" "%~dp0Viewer-35-Release\aurora-viewer.exe" %*
