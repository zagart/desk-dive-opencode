@echo off
setlocal EnableExtensions
cd /d "%~dp0"

for %%I in ("%~dp0..\..") do set "REPO_ROOT=%%~fI"

set "TARGET_DIR=%CARGO_TARGET_DIR%"
if not defined TARGET_DIR set "TARGET_DIR=%~dp0target"
set "LAUNCHER=%TARGET_DIR%\release\deskdive-opencode-launcher.exe"

if not exist "%LAUNCHER%" (
    echo Building DeskDive + OpenCode launcher ^(release^)...
    where cargo >nul 2>nul
    if errorlevel 1 (
        echo Rust/Cargo was not found on PATH. Install Rust 1.95 or newer, then run this file again.
        pause
        exit /b 1
    )
    cargo build --release --locked
    if errorlevel 1 (
        echo.
        echo Failed to build the launcher. Ensure Rust 1.95+ is installed and there is enough disk space.
        pause
        exit /b 1
    )
    if not exist "%LAUNCHER%" (
        echo The launcher executable was not found at "%LAUNCHER%" after building.
        pause
        exit /b 1
    )
)

rem Default DESKDIVE_BIN to this fork's built binary when available.
if not defined DESKDIVE_BIN if exist "%REPO_ROOT%\target\release\deskdive.exe" set "DESKDIVE_BIN=%REPO_ROOT%\target\release\deskdive.exe"
if not defined DESKDIVE_BIN if exist "%REPO_ROOT%\target\debug\deskdive.exe" set "DESKDIVE_BIN=%REPO_ROOT%\target\debug\deskdive.exe"
if not defined DESKDIVE_BIN if exist "%LOCALAPPDATA%\DeskDive\bin\deskdive.exe" set "DESKDIVE_BIN=%LOCALAPPDATA%\DeskDive\bin\deskdive.exe"

rem Install a Desktop shortcut on first run (no-op when it already exists).
if exist "%~dp0install-desktop-shortcut.ps1" (
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-desktop-shortcut.ps1" -IfMissing >nul 2>nul
)

start "" "%LAUNCHER%" %*
endlocal
