# 一键安装补丁版 WeaselServer.exe（需管理员 PowerShell 运行）
# 自动：停止服务 -> 首次备份原版 WeaselServer.exe.bak -> 复制补丁版 -> 重启小狼毫服务
param(
    [string]$WeaselDir = "",
    [string]$SourceExe = ""
)

$ErrorActionPreference = "Stop"
if (-not $WeaselDir) {
    $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot
    if (-not $regDir) { $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot }
    if ($regDir -and (Test-Path (Join-Path $regDir "WeaselServer.exe"))) {
        $WeaselDir = $regDir
    } else {
        $WeaselDir = "C:\Program Files\Rime\weasel-0.17.4"
    }
}
$weaselDir = $WeaselDir
$srcExe = if ($SourceExe) { $SourceExe } else { Join-Path $PSScriptRoot "output\WeaselServer.exe" }
$dstExe = Join-Path $weaselDir "WeaselServer.exe"
$bakExe = Join-Path $weaselDir "WeaselServer.exe.bak"

if (-not (Test-Path $srcExe)) { throw "未找到编译产物: $srcExe" }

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
Start-Process -FilePath $dstExe -WorkingDirectory $weaselDir
Start-Sleep -Milliseconds 800
$p = Get-Process WeaselServer -ErrorAction SilentlyContinue
if ($p) {
    Write-Host "[完成] 补丁版 WeaselServer.exe 已运行 (PID: $($p.Id))！按 Ctrl+Shift+A 开启即可体验无重叠单窗口。" -ForegroundColor Green
} else {
    Write-Host "[提示] 请手动运行 $weaselDir\start_service.bat" -ForegroundColor Yellow
}
