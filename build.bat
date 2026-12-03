@echo off
rem Double-click to build FlashSize.exe and the .msi installer into the dist folder.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0build.ps1"
echo.
pause
