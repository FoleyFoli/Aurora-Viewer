@echo off
setlocal
if exist "%~dp0Viewer-31\aurora-viewer.exe" goto launch
echo Run Build.cmd first.
pause
exit /b 1
:launch
start "Aurora Viewer" /D "%~dp0Viewer-31" "%~dp0Viewer-31\aurora-viewer.exe" %*
