# cmake-rs otherwise passes cl.exe as the assembler, overriding ASM.
# BoringSSL's ARM64 .S files need clang without cl.exe's flags.
set(CMAKE_ASM_COMPILER clang)
set(CMAKE_ASM_FLAGS "")
