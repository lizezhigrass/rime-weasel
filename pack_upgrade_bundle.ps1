# 打包一份零依赖原生融合版便携升级包，拷到任意 Windows 电脑双击「一键升级_AI缓存校对.bat」即可安装/升级
param(
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
if (-not $OutDir) {
    $OutDir = Join-Path $Root "dist\ai_buffer_upgrade_pack"
}

$WeaselExe   = Join-Path $Root "output\WeaselServer.exe"
$Tsf64Dll    = Join-Path $Root "output\weaselx64.dll"
$Tsf32Dll    = Join-Path $Root "output\weasel.dll"
$FfiDll      = Join-Path $Root "ai_buffer_rs\target\release\ai_buffer_ffi.dll"
if (-not (Test-Path $FfiDll)) { $FfiDll = Join-Path $Root "output\ai_buffer_ffi.dll" }
$SettingsExe = Join-Path $Root "ai_buffer_rs\target\release\ai_buffer_daemon.exe"
if (-not (Test-Path $SettingsExe)) { $SettingsExe = Join-Path $Root "output\ai_buffer_settings.exe" }

foreach ($req in @($WeaselExe, $Tsf64Dll, $FfiDll, $SettingsExe)) {
    if (-not (Test-Path $req)) { throw "缺少编译产物: $req，请先运行 build_weasel_server.ps1" }
}

if (Test-Path $OutDir) {
    Remove-Item $OutDir -Recurse -Force
}
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "output") | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "ai_buffer\rime_patches") | Out-Null

# 顶层升级脚本与还原脚本
foreach ($f in @("一键升级_AI缓存校对.bat", "upgrade_ai_buffer.ps1", "install_patched_server.ps1", "rollback_server.ps1")) {
    Copy-Item (Join-Path $Root $f) (Join-Path $OutDir $f) -Force
}

# 原生融合版核心二进制文件（不含任何 API Key）
Copy-Item $WeaselExe   (Join-Path $OutDir "output\WeaselServer.exe")      -Force
Copy-Item $Tsf64Dll    (Join-Path $OutDir "output\weaselx64.dll")         -Force
if (Test-Path $Tsf32Dll) {
    Copy-Item $Tsf32Dll (Join-Path $OutDir "output\weasel.dll")           -Force
}
Copy-Item $FfiDll      (Join-Path $OutDir "output\ai_buffer_ffi.dll")     -Force
Copy-Item $SettingsExe (Join-Path $OutDir "output\ai_buffer_settings.exe") -Force

# 脱敏配置模板、方案补丁片段与文档（严禁打包真实 ai_buffer_config.json）
foreach ($f in @("ai_buffer_config.example.json", "README.md")) {
    $src = Join-Path $Root "ai_buffer\$f"
    if (Test-Path $src) {
        Copy-Item $src (Join-Path $OutDir "ai_buffer\$f") -Force
    }
}
Copy-Item (Join-Path $Root "ai_buffer\rime_patches\*") (Join-Path $OutDir "ai_buffer\rime_patches\") -Force

$totalBytes = (Get-ChildItem $OutDir -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Host ""
Write-Host "[打包完成] 原生融合版便携升级包已生成: $OutDir" -ForegroundColor Green
Write-Host ("           总大小: {0:N2} MB（纯原生 TSF + Direct2D + Rust FFI，不含任何 API Key）" -f ($totalBytes / 1MB)) -ForegroundColor Cyan
Write-Host "           拷到其他 Windows 电脑后，双击「一键升级_AI缓存校对.bat」即可自动安装！" -ForegroundColor White
