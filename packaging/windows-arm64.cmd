@echo off
rem Use clang for BoringSSL's ARM64 assembly in both builds and tests.
set "CMAKE_TOOLCHAIN_FILE=%~dp0windows-arm64.cmake"
set "CMAKE_GENERATOR=Ninja"
rem Ninja's BoringSSL build can append /MD. MSVC reads _CL_ last.
set "_CL_=%_CL_% /MT"
exit /b 0
