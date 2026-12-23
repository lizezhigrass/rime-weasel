# 打包一份零依赖便携升级包（仅 ~3.3 MB），拷到任意 Windows 电脑双击「一键升级_AI缓存校对.bat」即可升级
param(
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
if (-not $OutDir) {
    $OutDir = Join-Path $Root "dist\ai_buffer_upgrade_pack"
}

$WeaselExe = Join-Path $Root "output\WeaselServer.exe"
$DaemonExe = Join-Path $Root "ai_buffer_rs\target\release\ai_buffer_daemon.exe"

if (-not (Test-Path $WeaselExe)) { throw "缺少 $WeaselExe，请先运行 build_weasel_server.ps1" }
if (-not (Test-Path $DaemonExe)) { throw "缺少 $DaemonExe，请先在 ai_buffer_rs 中运行 cargo build --release" }

if (Test-Path $OutDir) {
    Remove-Item $OutDir -Recurse -Force
}
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "output") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "ai_buffer\rime_patches") | Out-Null

# 顶层升级脚本与还原脚本
foreach ($f in @("一键升级_AI缓存校对.bat", "upgrade_ai_buffer.ps1", "install_patched_server.ps1", "rollback_server.ps1")) {
    Copy-Item (Join-Path $Root $f) (Join-Path $OutDir $f) -Force
}

# 两个零依赖原生可执行文件
Copy-Item $WeaselExe (Join-Path $OutDir "output\WeaselServer.exe") -Force
Copy-Item $DaemonExe (Join-Path $OutDir "ai_buffer\ai_buffer_daemon.exe") -Force

# Lua 拦截器、脱敏配置模板、启动脚本与文档（严禁打包真实 ai_buffer_config.json）
foreach ($f in @("ai_buffer.lua", "ai_buffer_config.example.json", "start_ai_buffer.vbs", "open_ai_buffer_settings.vbs", "install_ai_buffer_startup.bat", "README.md")) {
    $src = Join-Path $Root "ai_buffer\$f"
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $OutDir "ai_buffer\$f") -Force
    }
}
Copy-Item (Join-Path $Root "ai_buffer\rime_patches\*") (Join-Path $OutDir "ai_buffer\rime_patches\") -Force

$totalBytes = (Get-ChildItem $OutDir -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Host ""
Write-Host "[打包完成] 便携升级包已生成: $OutDir" -ForegroundColor Green
Write-Host ("           总大小: {0:N2} MB（零 Python 依赖，不含任何 API Key）" -f ($totalBytes / 1MB)) -ForegroundColor Cyan
Write-Host "           拷到其他 Windows 电脑后，双击「一键升级_AI缓存校对.bat」即可自动升级！" -ForegroundColor White
