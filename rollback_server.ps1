# 一键还原原版 WeaselServer.exe（需管理员 PowerShell 运行）
param(
    [string]$WeaselDir = ""
)

$ErrorActionPreference = "Stop"
if (-not $WeaselDir) {
    $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot
    if (-not $regDir) { $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot }
    if ($regDir -and (Test-Path (Join-Path $regDir "WeaselServer.exe"))) {
        $WeaselDir = $regDir
    } else {
        $cand = Get-ChildItem "C:\Program Files\Rime\weasel-*", "C:\Program Files (x86)\Rime\weasel-*" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
        $WeaselDir = if ($cand) { $cand.FullName } else { "C:\Program Files\Rime\weasel-0.18.0" }
    }
}
$dstExe = Join-Path $WeaselDir "WeaselServer.exe"
$bakExe = Join-Path $WeaselDir "WeaselServer.exe.bak"

if (-not (Test-Path $bakExe)) { throw "未找到原版备份: $bakExe" }
& (Join-Path $WeaselDir "stop_service.bat")
Start-Sleep -Milliseconds 600
Get-Process WeaselServer -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Copy-Item $bakExe $dstExe -Force
Start-Process "explorer.exe" -ArgumentList "`"$dstExe`""
Write-Host "[已还原] $WeaselDir 原版 WeaselServer.exe 已恢复并启动。" -ForegroundColor Green
