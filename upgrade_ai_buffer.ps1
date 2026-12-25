# Rime 小狼毫 0.18.0 · 原生融合版 AI 缓存校对一键升级 / 部署脚本
# 特点：
#   1) 100% 融入原生小狼毫（WeaselServer + weaselx64.dll + weasel.dll + ai_buffer_ffi.dll）
#   2) 原生 TSF 直接上屏（不碰剪贴板、不发模拟 Ctrl+V、零吞字）、原生 Direct2D 候选窗口
#   3) 彻底移除独立后台守护进程与开机自启脚本，保留现有 ai_buffer_config.json 与 API Key
#   4) 自动请求一次 UAC 管理员授权并备份原版文件，随时可用 rollback_server.ps1 一键回滚

param(
    [switch]$NoPause
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
$RimeDir = Join-Path $env:APPDATA "Rime"
$LuaDir = Join-Path $RimeDir "lua"

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  Rime 小狼毫 0.18.0 · 原生融合版 AI 缓存校对一键升级" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan

New-Item -ItemType Directory -Force -Path $LuaDir | Out-Null

# 确保首次安装有默认配置模板（绝不覆盖已有 ai_buffer_config.json）
$UserCfg = Join-Path $LuaDir "ai_buffer_config.json"
$ExampleCfg = Join-Path $Root "ai_buffer\ai_buffer_config.example.json"
if (Test-Path $UserCfg) {
    Write-Host "  [OK] 已检测到现有 ai_buffer_config.json，完整保留你的模型与 API Key" -ForegroundColor Green
} elseif (Test-Path $ExampleCfg) {
    Copy-Item $ExampleCfg $UserCfg -Force
    Write-Host "  [提示] 首次安装：已生成默认 ai_buffer_config.json，安装后请点托盘「AI 缓存校对设置」填入 API Key" -ForegroundColor Yellow
}

$SrcDir = Join-Path $Root "output"
$InstallScript = Join-Path $Root "install_patched_server.ps1"
if (-not (Test-Path $InstallScript)) { throw "未找到 $InstallScript" }
if (-not (Test-Path (Join-Path $SrcDir "WeaselServer.exe"))) { throw "未找到 $SrcDir\WeaselServer.exe" }
if (-not (Test-Path (Join-Path $SrcDir "weaselx64.dll")))    { throw "未找到 $SrcDir\weaselx64.dll" }
if (-not (Test-Path (Join-Path $SrcDir "ai_buffer_ffi.dll"))) { throw "未找到 $SrcDir\ai_buffer_ffi.dll" }

Write-Host "`n正在请求管理员权限安装原生融合版小狼毫组件..." -ForegroundColor Cyan
$argList = @(
    "-NoProfile", "-ExecutionPolicy", "Bypass",
    "-File", "`"$InstallScript`"",
    "-SourceDir", "`"$SrcDir`"",
    "-UserRimeDir", "`"$RimeDir`""
)
$proc = Start-Process powershell.exe -Verb RunAs -ArgumentList $argList -Wait -PassThru
if ($proc.ExitCode -ne 0) {
    throw "管理员安装脚本退出码异常 ($($proc.ExitCode))"
}

if (-not $NoPause) {
    Write-Host ""
    Read-Host "按回车键关闭窗口"
}
