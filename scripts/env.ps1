# Nạp toolchain cục bộ của workspace (dot-source: . .\scripts\env.ps1).
# Máy không có .toolchain (ví dụ GitHub Actions) dùng Rust đã cài sẵn trong PATH.
$Root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$Toolchain = Join-Path $Root '.toolchain'

if (Test-Path -LiteralPath (Join-Path $Toolchain 'cargo\bin\cargo.exe')) {
    $env:RUSTUP_HOME = Join-Path $Toolchain 'rustup'
    $env:CARGO_HOME = Join-Path $Toolchain 'cargo'
    $env:TEMP = Join-Path $Root '.tmp'
    $env:TMP = $env:TEMP
    New-Item -ItemType Directory -Force $env:TEMP | Out-Null
    $env:PATH = "$env:CARGO_HOME\bin;$Toolchain\llvm-mingw\bin;$env:PATH"
}
