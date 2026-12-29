::|Usage: install
::|Build and install both launcher files in BINROOT, then rebuild the user shims.
::|Requires build.cmd prerequisites and mirs.cmd on PATH.
@echo off
setlocal disabledelayedexpansion
if not defined BINROOT call conf-binroot.cmd || exit /b
call "%~dp0build.cmd" || exit /b
copy /b /y "%~dp0mise_shim_core.dll" "%BINROOT%\mise_shim_core.dll" >nul || exit /b 1
copy /b /y "%~dp0mise-shim.exe" "%BINROOT%\mise-shim.exe" >nul || exit /b 1
call mirs --force
exit /b %errorlevel%
