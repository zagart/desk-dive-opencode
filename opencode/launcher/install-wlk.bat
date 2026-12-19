@echo off
setlocal EnableExtensions

rem ============================================================================
rem Optional WhisperLiveKit bootstrap for the DeskDive + OpenCode launcher.
rem
rem Installs WhisperLiveKit from git main into a dedicated virtualenv unless an
rem existing install is detected. This script is optional and only runs when
rem invoked; the launcher GUI itself does not install WLK.
rem
rem Environment overrides:
rem   WLK_VENV_DIR         Target virtualenv folder.
rem                        Default: %USERPROFILE%\.local\share\whisperlivekit
rem   WLK_BIN              Existing wlk.exe path. When set and valid, the
rem                        script skips the install (same precedence as the
rem                        launcher's Auto-detect).
rem   WLK_FORCE_INSTALL=1  Reinstall into the venv even if wlk.exe exists.
rem                        Equivalent to passing --force.
rem
rem Exit codes:
rem   0  installed, or an existing install was detected
rem   1  usage error or unresolved home directory
rem   2  WLK_BIN is set but is not an existing file
rem   3  git is missing from PATH or could not run
rem   4  Python 3 was not found
rem   5  virtualenv creation failed
rem   6  pip upgrade failed
rem   7  WhisperLiveKit install failed
rem   8  wlk.exe was not found after install
rem ============================================================================

set "FORCE_INSTALL="
if defined WLK_FORCE_INSTALL if not "%WLK_FORCE_INSTALL%"=="0" set "FORCE_INSTALL=1"

set "ARG=%~1"
if "%ARG%"=="" goto :args_ok
if /i "%ARG%"=="--force" set "FORCE_INSTALL=1"
if /i "%ARG%"=="--force" goto :args_ok
if /i "%ARG%"=="--help" goto :usage_ok
if /i "%ARG%"=="-h" goto :usage_ok
goto :usage_error

:args_ok
rem --- Existing WLK_BIN wins, matching the launcher's discovery order. -------
if not defined WLK_BIN goto :check_venv
set "WLK_BIN_ATTR="
for %%I in ("%WLK_BIN%") do set "WLK_BIN_ATTR=%%~aI"
if not defined WLK_BIN_ATTR goto :err_wlk_bin_missing
if /i "%WLK_BIN_ATTR:~0,1%"=="d" goto :err_wlk_bin_dir
echo WhisperLiveKit is already installed via WLK_BIN:
echo   "%WLK_BIN%"
echo.
if defined FORCE_INSTALL echo Note: WLK_FORCE_INSTALL does not modify a WLK_BIN install; unset WLK_BIN to install into a venv.
echo Nothing to do. Press Auto-detect in the launcher Local WhisperLiveKit server panel.
exit /b 0

rem --- Target venv: WLK_VENV_DIR or the launcher-discovered default. ---------
:check_venv
set "CUSTOM_VENV=0"
if defined WLK_VENV_DIR set "CUSTOM_VENV=1"
if defined WLK_VENV_DIR set "VENV_DIR=%WLK_VENV_DIR:"=%"
if not defined VENV_DIR set "CUSTOM_VENV=0"
if not defined VENV_DIR if defined USERPROFILE set "VENV_DIR=%USERPROFILE%\.local\share\whisperlivekit"
if not defined VENV_DIR if defined HOME set "VENV_DIR=%HOME%\.local\share\whisperlivekit"
if not defined VENV_DIR goto :err_no_home
if "%VENV_DIR:~-1%"=="\" set "VENV_DIR=%VENV_DIR:~0,-1%"
set "WLK_EXE=%VENV_DIR%\Scripts\wlk.exe"
set "VENV_PY=%VENV_DIR%\Scripts\python.exe"

if not exist "%WLK_EXE%" goto :need_install
if defined FORCE_INSTALL goto :force_install
echo WhisperLiveKit is already installed:
echo   "%WLK_EXE%"
echo.
if "%CUSTOM_VENV%"=="0" goto :already_default
echo Nothing to do. Use Auto-detect in the launcher panel if this venv is a discovery root;
echo otherwise enter the path above manually or set WLK_BIN to it before launching.
exit /b 0

:already_default
echo Nothing to do. Press Auto-detect in the launcher Local WhisperLiveKit server panel.
exit /b 0

:force_install
echo Found existing WhisperLiveKit install:
echo   "%WLK_EXE%"
echo WLK_FORCE_INSTALL is set; reinstalling from git main...
goto :need_install

rem --- Install requirements: git, then Python 3. ------------------------------
:need_install
echo Installing WhisperLiveKit from git main...
where git >nul 2>nul
if errorlevel 1 goto :err_no_git
git --version >nul 2>nul
if errorlevel 1 goto :err_no_git

set "PYTHON_CMD="
py -3 -c "import sys" >nul 2>nul
if not errorlevel 1 set "PYTHON_CMD=py -3"
if defined PYTHON_CMD goto :python_found
python -c "import sys; sys.exit(0 if sys.version_info[0] == 3 else 1)" >nul 2>nul
if not errorlevel 1 set "PYTHON_CMD=python"
if defined PYTHON_CMD goto :python_found
python3 -c "import sys; sys.exit(0 if sys.version_info[0] == 3 else 1)" >nul 2>nul
if not errorlevel 1 set "PYTHON_CMD=python3"
if defined PYTHON_CMD goto :python_found
goto :err_no_python

:python_found
echo Using Python command: %PYTHON_CMD%
echo Creating virtualenv at:
echo   "%VENV_DIR%"
%PYTHON_CMD% -m venv "%VENV_DIR%"
if errorlevel 1 goto :err_venv_failed
if not exist "%VENV_PY%" goto :err_venv_python_missing

echo Upgrading pip...
"%VENV_PY%" -m pip install --upgrade pip
if errorlevel 1 goto :err_pip_upgrade

echo Installing WhisperLiveKit from git main; this can take a few minutes...
set "PIP_EXTRA="
if defined FORCE_INSTALL set "PIP_EXTRA=--force-reinstall"
"%VENV_PY%" -m pip install --upgrade %PIP_EXTRA% "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"
if errorlevel 1 goto :err_pip_install
if not exist "%WLK_EXE%" goto :err_wlk_missing

echo.
echo WhisperLiveKit installed successfully:
echo   "%WLK_EXE%"
echo.
echo Next steps:
echo   1. Open the launcher: run launch.bat in this folder.
echo   2. In step 2 choose "Local live transcription (WebSocket)".
if "%CUSTOM_VENV%"=="0" goto :success_default
echo   3. In the Local WhisperLiveKit server panel, click Auto-detect if this folder is a
echo      discovery root; otherwise enter the wlk.exe path above or set WLK_BIN to it.
echo   4. Click Test or Save and launch.
exit /b 0

:success_default
echo   3. In the Local WhisperLiveKit server panel, click Auto-detect; the default venv
echo      at "%VENV_DIR%" is discovered automatically.
echo   4. Click Test or Save and launch.
exit /b 0

rem --- Errors ----------------------------------------------------------------
:err_no_home
echo ERROR: Could not resolve a home directory: USERPROFILE and HOME are not set.
echo Set WLK_VENV_DIR to the virtualenv directory and run this file again.
exit /b 1

:err_wlk_bin_missing
echo ERROR: WLK_BIN is set to "%WLK_BIN%", but no file exists at that path.
echo Fix WLK_BIN or unset it with: set "WLK_BIN="
echo Then run this file again. The launcher treats an invalid WLK_BIN as an error
echo instead of falling back to Auto-detect.
exit /b 2

:err_wlk_bin_dir
echo ERROR: WLK_BIN points to a directory, not a wlk executable:
echo   "%WLK_BIN%"
echo Point WLK_BIN at the wlk.exe file or unset it, then run this file again.
exit /b 2

:err_no_git
echo ERROR: git was not found on PATH or could not run.
echo WhisperLiveKit must be installed from git main because PyPI 0.2.28 predates the
echo OpenAI Realtime endpoint. Install Git, make sure "git" is on PATH, reopen your
echo terminal, then run this file again.
exit /b 3

:err_no_python
echo ERROR: Python 3 was not found.
echo Checked: py -3, python, python3.
echo Install Python 3 from https://www.python.org/downloads/ with the py launcher or
echo Python on PATH, reopen your terminal, then run this file again.
exit /b 4

:err_venv_failed
echo ERROR: Could not create the virtualenv at:
echo   "%VENV_DIR%"
echo Troubleshooting:
echo   - Check that Python includes the venv module: python -m venv --help
echo   - Set WLK_VENV_DIR to a writable folder under your user profile.
echo   - Check that the drive has free space.
exit /b 5

:err_venv_python_missing
echo ERROR: Virtualenv creation finished, but this file was not found:
echo   "%VENV_PY%"
echo Delete the folder and retry, or set WLK_VENV_DIR to another folder.
exit /b 5

:err_pip_upgrade
echo ERROR: Failed to upgrade pip in the virtualenv.
echo Troubleshooting:
echo   - Check network/proxy access to PyPI.
echo   - Ensure pip is available: "%VENV_PY%" -m ensurepip --upgrade
echo   - Retry this script; existing files in the venv were not removed.
exit /b 6

:err_pip_install
echo ERROR: Failed to install WhisperLiveKit from git main.
echo Troubleshooting:
echo   - Check network access to github.com and PyPI, including proxy settings.
echo   - Make sure git is installed and on PATH.
echo   - For an existing install, retry with WLK_FORCE_INSTALL=1 or --force.
echo   - Manual fallback:
echo     "%VENV_PY%" -m pip install "git+https://github.com/QuentinFuxa/WhisperLiveKit.git"
exit /b 7

:err_wlk_missing
echo ERROR: pip finished, but the wlk executable was not found at:
echo   "%WLK_EXE%"
echo Check the pip output above, then inspect:
echo   "%VENV_DIR%\Scripts"
echo Retry with WLK_FORCE_INSTALL=1 or --force if the install is incomplete.
exit /b 8

:usage_ok
call :print_usage
exit /b 0

:usage_error
echo ERROR: Unknown argument: %ARG%
echo.
call :print_usage
exit /b 1

:print_usage
echo Usage: install-wlk.bat [--force]
echo.
echo Installs WhisperLiveKit from git main into a dedicated virtualenv at
echo   %%USERPROFILE%%\.local\share\whisperlivekit
echo unless WLK_VENV_DIR overrides the target folder. Existing installs are skipped.
echo.
echo Environment variables:
echo   WLK_VENV_DIR         Target virtualenv folder.
echo   WLK_BIN              Existing wlk.exe path; when set and valid, install is skipped.
echo   WLK_FORCE_INSTALL=1  Reinstall into the venv even when wlk.exe already exists.
echo.
echo Exit codes: 0 OK/already installed, 1 usage, 2 bad WLK_BIN, 3 git missing,
echo             4 Python 3 missing, 5 venv failed, 6 pip upgrade failed,
echo             7 WLK install failed, 8 wlk.exe missing after install.
exit /b 0
