::|Usage: vc command [args ...]
::|Use the installed Visual Studio C++ Build Tools for this command.
@echo off
setlocal
if defined VSCMD_VER goto :run
set "vsDir="
for /f "delims=" %%i in ('"%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath') do set "vsDir=%%i"
if not defined vsDir (
    echo Visual Studio C++ Build Tools not found. 1>&2
    exit /b 1
)
call "%vsDir%\Common7\Tools\VsDevCmd.bat" -no_logo -arch=x64 -host_arch=x64 || exit /b 1
:run
%*
