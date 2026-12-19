@echo off
setlocal EnableExtensions
rem ============================================================================
rem Build this fork's DeskDive release binary for the OpenCode launcher.
rem
rem Double-click this file, or run it from cmd:
rem   opencode\launcher\build-deskdive.bat [--no-pause]
rem
rem Runs `cargo build --release --locked --bin deskdive` from the repository
rem root (resolved relative to this script) and verifies that
rem target\release\deskdive.exe was produced. Next step: double-click launch.bat.
rem
rem Exit codes: 0 success, 1 usage/setup/binary-verification failure, or the
rem non-zero Cargo exit code when the build fails.
rem ============================================================================

for %%I in ("%~dp0..\..") do set "REPO_ROOT=%%~fI"
set "DESKDIVE_EXE=%REPO_ROOT%\target\release\deskdive.exe"
set "NO_PAUSE="

:parse_args
if "%~1"=="" goto :args_done
if /i "%~1"=="--no-pause" (
    set "NO_PAUSE=1"
    shift
    goto :parse_args
)
if /i "%~1"=="--help" goto :usage
if /i "%~1"=="-h" goto :usage
if /i "%~1"=="/?" goto :usage
echo ERROR: Unknown argument: "%~1"
call :print_usage
set "EXIT_CODE=1"
goto :finish

:usage
call :print_usage
exit /b 0

:args_done
if not exist "%REPO_ROOT%\Cargo.toml" (
    echo ERROR: Could not locate the DeskDive repository root at:
    echo   "%REPO_ROOT%"
    echo Keep this file inside opencode\launcher in the repository download.
    set "EXIT_CODE=1"
    goto :finish
)

where cargo >nul 2>nul
if errorlevel 1 goto :err_no_cargo

echo Building DeskDive ^(release^) from:
echo   "%REPO_ROOT%"
echo This is a large Rust build; the first release build can take several minutes.
echo.
cd /d "%REPO_ROOT%"
cargo build --release --locked --bin deskdive
set "BUILD_EXIT=%ERRORLEVEL%"
if not "%BUILD_EXIT%"=="0" goto :err_build_failed

if not exist "%DESKDIVE_EXE%" goto :err_binary_missing

echo.
echo DeskDive was built successfully:
echo   "%DESKDIVE_EXE%"
echo.
echo Next step: double-click launch.bat in this folder ^(opencode\launcher\launch.bat^)
echo to start the DeskDive + OpenCode setup wizard.
echo launch.bat prefers this fork-built DeskDive binary automatically.
set "EXIT_CODE=0"
goto :finish

:err_no_cargo
echo.
echo ERROR: Rust/Cargo was not found on PATH.
echo Install Rust 1.95 or newer with the installer from:
echo   https://rustup.rs
echo After installing Rust, open a new window or restart Windows if needed,
echo then double-click build-deskdive.bat again.
set "EXIT_CODE=1"
goto :finish

:err_build_failed
echo.
echo ERROR: Building DeskDive failed ^(Cargo exit code %BUILD_EXIT%^).
echo Check the Cargo output above. Common causes:
echo   - not enough disk space for the release build;
echo   - Rust is older than 1.95 ^(update from https://rustup.rs^);
echo   - a network or proxy problem while downloading crates.
echo No DeskDive binary was produced by this run.
set "EXIT_CODE=%BUILD_EXIT%"
if "%EXIT_CODE%"=="0" set "EXIT_CODE=1"
goto :finish

:err_binary_missing
echo.
echo ERROR: Cargo finished, but the expected binary was not found:
echo   "%DESKDIVE_EXE%"
if defined CARGO_TARGET_DIR echo Note: CARGO_TARGET_DIR is set to "%CARGO_TARGET_DIR%", so Cargo may have written release\deskdive.exe there instead.
if defined CARGO_TARGET_DIR echo Unset CARGO_TARGET_DIR before running this helper, or point DESKDIVE_BIN at the built deskdive.exe.
echo Check the Cargo output above and try again.
set "EXIT_CODE=1"
goto :finish

:finish
call :maybe_pause
exit /b %EXIT_CODE%

:maybe_pause
if defined NO_PAUSE exit /b 0
setlocal
set "CMDLINE=%CMDCMDLINE:"=%"
if /i not "%CMDLINE:/c=%"=="%CMDLINE%" (
    echo.
    pause
)
endlocal
exit /b 0

:print_usage
echo Usage: build-deskdive.bat [--no-pause] [--help]
echo.
echo Builds this fork's DeskDive release binary ^(target\release\deskdive.exe^)
echo from the repository root. Double-click this file, then double-click launch.bat.
echo.
echo Options:
echo   --no-pause  Do not pause at the end ^(for scripts or automation^).
echo   --help      Show this help.
exit /b 0
