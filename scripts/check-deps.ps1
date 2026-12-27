<#
.SYNOPSIS
  Kiểm tra luật biên phụ thuộc trong CAPABILITY-MAP.md và chặn renderer Skia.
#>
param([string]$Target = 'x86_64-pc-windows-msvc')

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'env.ps1')
Push-Location $Root
try {
    $json = (cargo metadata --locked --format-version 1 --filter-platform $Target) -join "`n"
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata lỗi' }
    if ($PSVersionTable.PSVersion.Major -ge 6) {
        $meta = $json | ConvertFrom-Json -AsHashtable
    }
    else {
        # ConvertFrom-Json của PowerShell 5.1 giới hạn 2 MB.
        Add-Type -AssemblyName System.Web.Extensions
        $parser = New-Object System.Web.Script.Serialization.JavaScriptSerializer
        $parser.MaxJsonLength = [int]::MaxValue
        $meta = $parser.DeserializeObject($json)
    }
    $names = @{}
    foreach ($pkg in $meta['packages']) { $names[$pkg['id']] = $pkg['name'] }

    $platform = 'winkit-core', 'winkit-win'
    $features = 'winkit-plugins', 'winkit-quick-hub', 'winkit-disk-radar', 'winkit-lan-drop'
    # Crate nội bộ được phép phụ thuộc trực tiếp; crate mới phải khai báo ở đây.
    $allowed = @{
        'winkit-core'       = @()
        'winkit-win'        = @()
        'winkit-plugins'    = @('winkit-core')
        'winkit-quick-hub'  = $platform
        'winkit-disk-radar' = $platform
        'winkit-lan-drop'   = $platform
        'winkit-app'        = $platform + $features
        'winkit-bench'      = $platform + $features
    }
    $forbidden = @{
        'winkit-core' = 'slint', 'windows', 'windows-core'
        'winkit-win'  = 'slint', 'tokio'
    }
    foreach ($f in $features) { $forbidden[$f] = @('slint') }

    $violations = @()
    $checked = 0
    foreach ($node in $meta['resolve']['nodes']) {
        if ($meta['workspace_members'] -notcontains $node['id']) { continue }
        $source = $names[$node['id']]
        $checked++
        if (-not $allowed.ContainsKey($source)) { $violations += "$source chưa có luật trong check-deps.ps1"; continue }
        foreach ($edge in $node['deps']) {
            $dest = $names[$edge['pkg']]
            $internal = $dest -like 'winkit-*' -and $allowed[$source] -notcontains $dest
            if ($internal -or $forbidden[$source] -contains $dest) { $violations += "$source -> $dest" }
        }
    }

    # Xét cây feature thực sự bật; Cargo.lock liệt kê cả renderer tùy chọn không dùng.
    $tree = cargo tree --locked -p winkit-app --target $Target -e normal,build --prefix none
    if ($LASTEXITCODE -ne 0) { throw 'cargo tree lỗi' }
    if ($tree -match '^(i-slint-renderer-skia|skia-)') { $violations += 'winkit-app đang bật Skia' }
    if (-not ($tree -match '^i-slint-renderer-software ')) { $violations += 'winkit-app thiếu software renderer' }

    if ($violations) {
        $violations | ForEach-Object { Write-Host "VI PHẠM  $_" }
        exit 1
    }
    Write-Host "OK: $checked crate đúng biên phụ thuộc, chỉ dùng software renderer ($Target)."
}
finally { Pop-Location }
