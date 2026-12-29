::|Usage: build
::|Build the small launcher and shared Rust resolver for this BINROOT.
::|The DLL path is fixed at build time. Run install.cmd to deploy both parts.
@echo off
setlocal
if not defined BINROOT (
    echo Set BINROOT to the absolute installation directory. 1>&2
    exit /b 1
)
pushd "%~dp0" || exit /b 1
set "MISE_SHIM_DLL=%BINROOT%\mise_shim_core.dll"
call "%~dp0vc.cmd" cargo build --locked --release --features tiny --bin mise-shim || goto :failed
:: Build just the DLL last so full LTO can optimize across crates. Leave the
:: manifest's rlib available for the standalone launcher and the test suite.
call "%~dp0vc.cmd" cargo rustc --locked --release --features tiny --lib --crate-type cdylib || goto :failed
copy /b /y "target\release\mise_shim_core.dll" "mise_shim_core.dll" >nul || goto :failed
copy /b /y "target\release\mise-shim.exe" "mise-shim.exe" >nul || goto :failed
popd
exit /b 0

:failed
popd
exit /b 1
