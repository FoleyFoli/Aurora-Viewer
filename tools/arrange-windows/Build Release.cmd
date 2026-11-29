@echo off
call "%~dp0Build.cmd" -Release %*
exit /b %ERRORLEVEL%
