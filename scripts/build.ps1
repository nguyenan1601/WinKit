<#
.SYNOPSIS
  Build winkit.exe bản phát hành, thay bản cũ trong dist\ rồi dọn target\ và .tmp\.
.PARAMETER KeepTarget
  Giữ lại target\ và .tmp\ (dùng trong CI hoặc khi cần build lặp nhanh).
#>
[CmdletBinding()]
param([switch]$KeepTarget)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'env.ps1')

$target = Join-Path $Root 'target'
$dist = Join-Path $Root 'dist'
$scratch = Join-Path $Root '.tmp'
$env:CARGO_TARGET_DIR = $target

Push-Location $Root
try {
    cargo build --release --locked -p winkit-app --bin winkit
    if ($LASTEXITCODE -ne 0) { throw "cargo build lỗi (mã $LASTEXITCODE); bản cũ trong dist\ được giữ nguyên." }
    $built = Join-Path $target 'release\winkit.exe'
    $hash = (Get-FileHash -LiteralPath $built).Hash

    # Chỉ xóa bản cũ sau khi bản mới đã build xong.
    if (Test-Path -LiteralPath $dist) { Remove-Item -LiteralPath $dist -Recurse -Force }
    New-Item -ItemType Directory $dist | Out-Null
    $exe = Copy-Item -LiteralPath $built -Destination $dist -PassThru
    if ((Get-FileHash -LiteralPath $exe.FullName).Hash -ne $hash) { throw 'Bản sao trong dist\ không khớp bản build.' }

    if (-not $KeepTarget) {
        foreach ($path in $target, $scratch) {
            if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force }
        }
    }
    '{0}  {1:N2} MiB  SHA256 {2}' -f $exe.FullName, ($exe.Length / 1MB), $hash
}
finally { Pop-Location }
