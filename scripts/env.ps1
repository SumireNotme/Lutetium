$root = Split-Path -Parent $PSScriptRoot
$tools = Join-Path $root ".tools"
if (Test-Path "$tools\cargo\bin\cargo.exe") {
    $env:CARGO_HOME = "$tools\cargo"
    $env:RUSTUP_HOME = "$tools\rustup"
    $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
}
if (Test-Path "$tools\msvc\sdk\lib\um\x86_64\kernel32.lib") {
    $env:LIB = "$tools\msvc\crt\lib\x86_64;$tools\msvc\sdk\lib\um\x86_64;$tools\msvc\sdk\lib\ucrt\x86_64"
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = "$(rustc --print sysroot)\lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe"
}
$env:CARGO_BUILD_JOBS = "6"
$env:CARGO_TERM_COLOR = "never"
