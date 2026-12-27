# Cài Rust gnullvm + LLVM-MinGW vào .toolchain\ để build cục bộ mà không cần Visual Studio.
$ErrorActionPreference = 'Stop'
$Root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$Toolchain = Join-Path $Root '.toolchain'
$env:RUSTUP_HOME = Join-Path $Toolchain 'rustup'
$env:CARGO_HOME = Join-Path $Toolchain 'cargo'
$env:TEMP = Join-Path $Root '.tmp'
$env:TMP = $env:TEMP
New-Item -ItemType Directory -Force $env:TEMP, $Toolchain | Out-Null
$env:PATH = "$env:CARGO_HOME\bin;$Toolchain\llvm-mingw\bin;$env:PATH"

function Get-VerifiedArchive([string]$Url, [string]$OutFile, [string]$Sha256) {
    curl.exe --fail --silent --show-error --location --retry 3 $Url --output $OutFile
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $OutFile).Hash -ne $Sha256) {
        throw "Download or SHA256 check failed for $Url"
    }
}

if (!(Test-Path -LiteralPath "$Toolchain\llvm-mingw\bin\x86_64-w64-mingw32-clang.exe")) {
    $zip = Join-Path $env:TEMP 'llvm.zip'
    Get-VerifiedArchive 'https://github.com/mstorsjo/llvm-mingw/releases/download/20261215/llvm-mingw-20261215-ucrt-x86_64.zip' $zip '3a8a99a53ba23f48e8f9c41214e3170a97aeb1b0b7d9dd2eb4e2c514669a2797'
    New-Item -ItemType Directory -Force "$Toolchain\llvm-mingw" | Out-Null
    tar.exe -xf $zip -C "$Toolchain\llvm-mingw" --strip-components 1
    if ($LASTEXITCODE -ne 0) { throw 'LLVM extraction failed' }
}

if (!(Test-Path -LiteralPath "$env:CARGO_HOME\bin\rustup.exe")) {
    $init = Join-Path $env:TEMP 'rustup-init.exe'
    Get-VerifiedArchive 'https://static.rust-lang.org/rustup/archive/1.29.4/x86_64-pc-windows-gnu/rustup-init.exe' $init '3363F8D4543CB7FC4FCCD01ACFD3CAB48D17D6C2243E4FD8E8CC82DB71AD5DEF'
    & $init -y --no-modify-path --default-host x86_64-pc-windows-gnullvm --default-toolchain none
    if ($LASTEXITCODE -ne 0) { throw 'rustup-init failed' }
}
$triple = '1.101.0-x86_64-pc-windows-gnullvm'
rustup toolchain install $triple --profile minimal -c clippy -c rustfmt --force-non-host
if ($LASTEXITCODE -ne 0) { throw 'Rust installation failed' }
rustup default $triple
if ($LASTEXITCODE -ne 0) { throw 'Rust selection failed' }
rustc -vV
