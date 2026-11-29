@echo off
setlocal
set "PSModulePath="
if /i "%VSCMD_ARG_TGT_ARCH%"=="x64" goto build
if /i "%VSCMD_ARG_TGT_ARCH%"=="amd64" goto build
set "vswhere=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%vswhere%" goto build
set "vsInstall="
for /f "usebackq delims=" %%I in (`"%vswhere%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath`) do set "vsInstall=%%I"
if not defined vsInstall goto build
if not exist "%vsInstall%\Common7\Tools\VsDevCmd.bat" goto build
call "%vsInstall%\Common7\Tools\VsDevCmd.bat" -no_logo -arch=x64 -host_arch=x64
:build
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0Build.ps1" %*
set "build_rc=%ERRORLEVEL%"
if not "%build_rc%"=="0" pause
exit /b %build_rc%
