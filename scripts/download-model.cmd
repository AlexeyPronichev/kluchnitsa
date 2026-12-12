@echo off
rem Downloads the llama.cpp engine and the Qwen model (about 7 GB) next to this file.
chcp 65001 >nul
rem Windows PowerShell must not pick up PowerShell 7 modules.
set "PSModulePath="
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0fetch-ai.ps1" -Dest "%~dp0."
echo.
pause