@echo off
setlocal
set "AURORA_DEMO=1"
set "AURORA_DEMO_PLACER=local"
if /I "%~1"=="boundary" set "AURORA_DEMO_PLACER=boundary"
if /I "%~1"=="groups" set "AURORA_DEMO_PLACER=1"
if /I "%~1"=="parcels" set "AURORA_DEMO_PLACER=parcels"
if /I "%~1"=="parcels-no-entry" set "AURORA_DEMO_PLACER=parcels-no-entry"
call "%~dp0Run.cmd" --title "Scene Builder Workshop"
