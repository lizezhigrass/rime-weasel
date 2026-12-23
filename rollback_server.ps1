# 一键还原原版 WeaselServer.exe（需管理员 PowerShell 运行）
$ErrorActionPreference = "Stop"
$weaselDir = "C:\Program Files\Rime\weasel-0.17.4"
$dstExe = Join-Path $weaselDir "WeaselServer.exe"
$bakExe = Join-Path $weaselDir "WeaselServer.exe.bak"

if (-not (Test-Path $bakExe)) { throw "未找到原版备份: $bakExe" }
& (Join-Path $weaselDir "stop_service.bat")
Start-Sleep -Milliseconds 600
Get-Process WeaselServer -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
Copy-Item $bakExe $dstExe -Force
Start-Process -FilePath $dstExe -WorkingDirectory $weaselDir
Write-Host "[已还原] 原版 WeaselServer.exe 已恢复并启动。" -ForegroundColor Green
