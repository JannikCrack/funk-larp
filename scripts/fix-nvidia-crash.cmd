@echo off
setlocal
title funk-larp - Fix NVIDIA Shader Heap (0x887A0005)
set "LARP_ROOT=%~dp0"
if "%LARP_ROOT:~-1%"=="\" set "LARP_ROOT=%LARP_ROOT:~0,-1%"

net session >nul 2>&1
if errorlevel 1 (
    echo Requesting Administrator permission to update the NVIDIA driver profile...
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b %errorlevel%
)

if not exist "%LARP_ROOT%\bin\larp.exe" (
    echo ERROR: "%LARP_ROOT%\bin\larp.exe" not found.
    pause
    exit /b 1
)

echo ====================================================================
echo  Fix NVIDIA GPU Device Removed Crash (exit -2005270523 / 0x887A0005)
echo ====================================================================
echo.
echo  NVIDIA's driver defaults to a 512 MiB shader heap, which overflows
echo  right after the loading screen. Raising it to 2048 or 1024 MiB fixes it.
echo.
echo  Choose your GPU VRAM size:
echo    [1] 2048 MiB - 12 GB+ VRAM (RTX 3060 12GB, 4070/4080/4090, 5070/5080/5090)
echo    [2] 1024 MiB -  8-10 GB VRAM (RTX 3070, 3080 10GB, 4060/4060 Ti 8GB)
echo    [3] Check current status only
echo.
choice /c 123 /n /m "Press 1, 2, or 3: "
if errorlevel 3 goto :check
if errorlevel 2 (
    set "HEAP_MB=1024"
) else (
    set "HEAP_MB=2048"
)

echo.
echo Applying %HEAP_MB% MiB NVIDIA shader heap profile to "%LARP_ROOT%\bin\larp.exe"...
"%LARP_ROOT%\bin\larp.exe" nv-profile --mb %HEAP_MB%

:check
echo.
echo Current NVIDIA shader heap status:
"%LARP_ROOT%\bin\larp.exe" nv-profile
echo.
echo Done! Launch the game normally with play-1440p.cmd / play-1080p.cmd (not as Admin).
echo.
pause
