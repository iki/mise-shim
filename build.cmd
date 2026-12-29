::|Usage: build
::|Build the Windows launcher with Rust and MSVC. Keep mise's embedded markers uncompressed.
@echo off
setlocal
pushd "%~dp0" || exit /b 1
call "%~dp0vc.cmd" cargo build --locked --release || goto :failed
copy /b /y "target\release\mise-shim.exe" "mise-shim.exe" >nul || goto :failed
popd
exit /b 0

:failed
popd
exit /b 1
