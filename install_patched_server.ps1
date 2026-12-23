# 一键安装补丁版 WeaselServer.exe（需管理员 PowerShell 运行）
# 自动：校验版本匹配 -> 停止服务 -> 首次备份原版 WeaselServer.exe.bak -> 复制补丁版 -> 重启小狼毫服务
param(
    [string]$WeaselDir = "",
    [string]$SourceExe = "",
    [string]$ExpectedVersion = "0.18.0",
    [switch]$ForceVersionMismatch
)

$ErrorActionPreference = "Stop"
if (-not $WeaselDir) {
    $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot
    if (-not $regDir) { $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot }
    if ($regDir -and (Test-Path (Join-Path $regDir "WeaselServer.exe"))) {
        $WeaselDir = $regDir
    } else {
        $WeaselDir = "C:\Program Files\Rime\weasel-0.18.0"
    }
}
$weaselDir = $WeaselDir
$srcExe = if ($SourceExe) { $SourceExe } else { Join-Path $PSScriptRoot "output\WeaselServer.exe" }
$dstExe = Join-Path $weaselDir "WeaselServer.exe"
$bakExe = Join-Path $weaselDir "WeaselServer.exe.bak"

if (-not (Test-Path $srcExe)) { throw "未找到编译产物: $srcExe" }
if (-not (Test-Path $dstExe)) { throw "未找到目标小狼毫程序: $dstExe" }

# 版本校验：防止跨小狼毫大/小版本覆盖导致 boost::archive::archive_exception: input stream error
function Get-WeaselBinaryVersion([string]$ExePath) {
    $vi = (Get-Item $ExePath).VersionInfo
    if ($vi.ProductVersion -match '^(\d+\.\d+\.\d+)') { return $matches[1] }
    if ($vi.FileVersion -match '^(\d+\.\d+\.\d+)') { return $matches[1] }
    # WeaselServer.rc 的多语言资源块有时会导致 .NET VersionInfo 为空，回退读取内嵌 UTF-16LE 版本字符串
    $bytes = [System.IO.File]::ReadAllBytes($ExePath)
    $text = [System.Text.Encoding]::Unicode.GetString($bytes)
    $hits = @([regex]::Matches($text, 'ProductVersion\x00+(0\.\d+\.\d+)|(?<!\d)(0\.\d+\.\d+)\.ai') | ForEach-Object {
        if ($_.Groups[1].Success) { $_.Groups[1].Value } else { $_.Groups[2].Value }
    } | Select-Object -Unique)
    if ($hits.Count -gt 0) { return $hits[0] }
    $fallback = @([regex]::Matches($text, '(?<!\d)(0\.\d+\.\d+)(?!\.\d)') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
    if ($fallback.Count -eq 1) { return $fallback[0] }
    return $null
}

$dirVer = $null
if ((Split-Path -Leaf $weaselDir) -match '^weasel-(\d+\.\d+\.\d+)') {
    $dirVer = $matches[1]
}
$srcVer = Get-WeaselBinaryVersion $srcExe

if (-not $ForceVersionMismatch) {
    if ($dirVer -and $srcVer -and ($dirVer -ne $srcVer)) {
        throw "版本不匹配！补丁版 WeaselServer.exe 为 $srcVer，但目标目录为 $weaselDir ($dirVer)。跨版本替换会导致 Boost IPC 序列化异常（input stream error）。请先使用对应版本重新编译，或确认后加 -ForceVersionMismatch。"
    }
    if ($dirVer -and $ExpectedVersion -and ($dirVer -ne $ExpectedVersion)) {
        throw "版本不匹配！本脚本预期目标小狼毫版本为 $ExpectedVersion，但检测到 $weaselDir ($dirVer)。请使用与 $dirVer 对应的分支重新编译，或确认后加 -ForceVersionMismatch。"
    }
    if ($srcVer -and $ExpectedVersion -and ($srcVer -ne $ExpectedVersion)) {
        throw "版本不匹配！待安装的补丁版 WeaselServer.exe 版本为 $srcVer，与预期版本 $ExpectedVersion 不符。"
    }
}

$dirVerLabel = if ($dirVer) { $dirVer } else { "未知" }
$srcVerLabel = if ($srcVer) { $srcVer } else { $ExpectedVersion }
Write-Host "[校验通过] 目标目录: $weaselDir (版本: $dirVerLabel, 补丁版本: $srcVerLabel)" -ForegroundColor Green

Write-Host "[1/4] 停止小狼毫服务..." -ForegroundColor Cyan
& (Join-Path $weaselDir "stop_service.bat")
Start-Sleep -Milliseconds 600
Get-Process WeaselServer -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

if (-not (Test-Path $bakExe)) {
    Write-Host "[2/4] 备份原版 WeaselServer.exe -> WeaselServer.exe.bak" -ForegroundColor Cyan
    Copy-Item $dstExe $bakExe -Force
} else {
    Write-Host "[2/4] 已存在原版备份 WeaselServer.exe.bak，跳过覆盖备份" -ForegroundColor Yellow
}

Write-Host "[3/4] 覆盖安装补丁版 WeaselServer.exe..." -ForegroundColor Cyan
Copy-Item $srcExe $dstExe -Force

Write-Host "[4/4] 启动小狼毫服务..." -ForegroundColor Cyan
Start-Process "explorer.exe" -ArgumentList "`"$dstExe`""
Start-Sleep -Milliseconds 1200
$p = Get-Process WeaselServer -ErrorAction SilentlyContinue
if ($p) {
    Write-Host "[完成] 补丁版 WeaselServer.exe 已运行 (PID: $($p.Id))！按 Ctrl+Shift+A 开启即可体验无重叠单窗口。" -ForegroundColor Green
} else {
    Write-Host "[提示] 请手动运行 $weaselDir\start_service.bat" -ForegroundColor Yellow
}
