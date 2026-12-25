# 一键安装原生融合版小狼毫 0.18.0
# 同时部署 Program Files\Rime\weasel-0.18.0 与 Windows\System32\weasel.dll / SysWOW64\weasel.dll（TSF 实际加载路径）
# 需管理员 PowerShell 运行（或直接双击 一键升级_AI缓存校对.bat 自动请求提权）
param(
    [string]$WeaselDir = "",
    [string]$SourceDir = "",
    [string]$UserRimeDir = "",
    [string]$ExpectedVersion = "0.18.0",
    [switch]$ForceVersionMismatch
)

$ErrorActionPreference = "Stop"

# Win32 MoveFileExW 用于在重命名被占用的旧 DLL 后标记重启自动清理
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class Win32FileOps {
    [DllImport("kernel32.dll", SetLastError=true, CharSet=CharSet.Unicode)]
    public static extern bool MoveFileEx(string lpExistingFileName, string lpNewFileName, int dwFlags);
    public const int MOVEFILE_DELAY_UNTIL_REBOOT = 0x4;
}
"@ -ErrorAction SilentlyContinue

if (-not $WeaselDir) {
    $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot
    if (-not $regDir) { $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot }
    if ($regDir -and (Test-Path (Join-Path $regDir "WeaselServer.exe"))) {
        $WeaselDir = $regDir
    } else {
        $WeaselDir = "C:\Program Files\Rime\weasel-0.18.0"
    }
}
if (-not $SourceDir) { $SourceDir = Join-Path $PSScriptRoot "output" }
if (-not $UserRimeDir) { $UserRimeDir = Join-Path $env:APPDATA "Rime" }

$srcServer = Join-Path $SourceDir "WeaselServer.exe"
$srcTsf64  = Join-Path $SourceDir "weaselx64.dll"
$srcTsf32  = Join-Path $SourceDir "weasel.dll"
$srcFfi    = Join-Path $SourceDir "ai_buffer_ffi.dll"
$srcCfgExe = Join-Path $SourceDir "ai_buffer_settings.exe"

foreach ($req in @($srcServer, $srcTsf64, $srcFfi)) {
    if (-not (Test-Path $req)) { throw "缺少编译产物: $req" }
}
if (-not (Test-Path (Join-Path $WeaselDir "WeaselServer.exe"))) {
    throw "未找到目标小狼毫目录: $WeaselDir"
}

$dirVer = $null
if ((Split-Path -Leaf $WeaselDir) -match '^weasel-(\d+\.\d+\.\d+)') {
    $dirVer = $matches[1]
}
if (-not $ForceVersionMismatch -and $dirVer -and $ExpectedVersion -and ($dirVer -ne $ExpectedVersion)) {
    throw "版本不匹配！目标目录为 $WeaselDir ($dirVer)，本安装包面向 Weasel $ExpectedVersion。确认后可加 -ForceVersionMismatch。"
}

# 解析真实 64 位 System32 与 32 位 SysWOW64 目录（兼容 32 位/64 位 PowerShell）
$sys64Dir = if ([Environment]::Is64BitOperatingSystem -and -not [Environment]::Is64BitProcess) {
    Join-Path $env:WINDIR "Sysnative"
} else {
    Join-Path $env:WINDIR "System32"
}
$sys32Dir = Join-Path $env:WINDIR "SysWOW64"

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  安装原生融合版小狼毫 Weasel $ExpectedVersion (无独立守护进程)" -ForegroundColor Cyan
Write-Host "  程序目录: $WeaselDir" -ForegroundColor Gray
Write-Host "  TSF 路径: $sys64Dir\weasel.dll (x64)" -ForegroundColor Gray
Write-Host "  用户目录: $UserRimeDir" -ForegroundColor Gray
Write-Host "============================================================" -ForegroundColor Cyan

# 安全替换可能被运行中软件占用的 DLL（重命名旧文件再写入新文件，避免重启系统）
function Install-FileSafe([string]$Src, [string]$Dst, [bool]$KeepBackup, [string]$BackupPath = "") {
    $name = Split-Path -Leaf $Dst
    $dir  = Split-Path -Parent $Dst
    $bak  = if ($BackupPath) { $BackupPath } else { "$Dst.bak" }
    if ($KeepBackup -and (Test-Path $Dst) -and -not (Test-Path $bak)) {
        Copy-Item $Dst $bak -Force
        Write-Host "  [备份] $Dst -> $bak" -ForegroundColor DarkGray
    }
    # 清理之前残留的 .old.* 文件
    Get-ChildItem $dir -Filter "$name.old.*" -ErrorAction SilentlyContinue | ForEach-Object {
        Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue
    }
    try {
        Copy-Item $Src $Dst -Force -ErrorAction Stop
        Write-Host "  [OK] 已更新 $Dst" -ForegroundColor Green
    } catch {
        $stamp = Get-Date -Format "yyyyMMddHHmmss"
        $oldMoved = "$Dst.old.$stamp"
        Move-Item $Dst $oldMoved -Force
        Copy-Item $Src $Dst -Force
        [Win32FileOps]::MoveFileEx($oldMoved, $null, [Win32FileOps]::MOVEFILE_DELAY_UNTIL_REBOOT) | Out-Null
        Write-Host "  [OK] 已热替换 $Dst（旧文件正被已打开软件占用，新开软件立即生效，重启后自动清理旧副本）" -ForegroundColor Yellow
    }
}

# 1. 停止旧版外挂守护进程与小狼毫服务
Write-Host "`n[1/5] 停止旧版外挂进程与小狼毫服务..." -ForegroundColor Cyan
Get-Process ai_buffer_daemon -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name='pythonw.exe' OR Name='python.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -match 'ai_buffer_daemon\.py' } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
$stopBat = Join-Path $WeaselDir "stop_service.bat"
if (Test-Path $stopBat) { & $stopBat | Out-Null }
Start-Sleep -Milliseconds 600
Get-Process WeaselServer -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

# 2. 部署原生融合版二进制文件（含 System32 / SysWOW64 真实 TSF 加载路径）
Write-Host "`n[2/5] 安装原生融合版核心文件与 TSF DLL..." -ForegroundColor Cyan
Install-FileSafe $srcServer (Join-Path $WeaselDir "WeaselServer.exe") $true
Install-FileSafe $srcTsf64  (Join-Path $WeaselDir "weaselx64.dll")    $true
if (Test-Path $srcTsf32) {
    Install-FileSafe $srcTsf32 (Join-Path $WeaselDir "weasel.dll") $true
}
Install-FileSafe $srcFfi (Join-Path $WeaselDir "ai_buffer_ffi.dll") $false
if (Test-Path $srcCfgExe) {
    Install-FileSafe $srcCfgExe (Join-Path $WeaselDir "ai_buffer_settings.exe") $false
}

# 关键：Windows TSF 注册表实际加载的是 System32\weasel.dll (x64) 和 SysWOW64\weasel.dll (x86)
$sys64Weasel = Join-Path $sys64Dir "weasel.dll"
if (Test-Path $sys64Weasel) {
    Install-FileSafe $srcTsf64 $sys64Weasel $true (Join-Path $WeaselDir "weaselx64.dll.bak")
}
$sys32Weasel = Join-Path $sys32Dir "weasel.dll"
if ((Test-Path $srcTsf32) -and (Test-Path $sys32Weasel)) {
    Install-FileSafe $srcTsf32 $sys32Weasel $true (Join-Path $WeaselDir "weasel.dll.bak")
}

# 3. 移除旧版外挂开机自启（原生版不再需要常驻守护进程）
Write-Host "`n[3/5] 清理旧版外挂自启项..." -ForegroundColor Cyan
$userProfile = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $UserRimeDir))
$startupVbs = Join-Path $userProfile "AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\RimeAIBufferDaemon.vbs"
if (Test-Path $startupVbs) {
    Remove-Item $startupVbs -Force -ErrorAction SilentlyContinue
    Write-Host "  [OK] 已移除旧版开机自启 $startupVbs" -ForegroundColor Green
} else {
    Write-Host "  [OK] 无需清理旧自启项" -ForegroundColor Green
}

# 4. 从 wanxiang_pro.custom.yaml 移除旧 lua_processor@*ai_buffer（保留 ai_buffer 开关与 Ctrl+Shift+A）
Write-Host "`n[4/5] 迁移 Rime 配置至原生模式（保留已有 API Key 与开关）..." -ForegroundColor Cyan
$yamlPath = Join-Path $UserRimeDir "wanxiang_pro.custom.yaml"
if (Test-Path $yamlPath) {
    $lines = [System.IO.File]::ReadAllLines($yamlPath, [System.Text.Encoding]::UTF8)
    $changed = $false
    $newLines = New-Object System.Collections.Generic.List[string]
    foreach ($ln in $lines) {
        if ($ln -match '^\s*"?engine/processors/@before 0"?\s*:\s*lua_processor@\*ai_buffer\s*$') {
            $newLines.Add("  # 已升级为小狼毫原生融合版（内置 ai_buffer_ffi.dll），不再需要 lua_processor@*ai_buffer")
            $changed = $true
        } else {
            $newLines.Add($ln)
        }
    }
    if ($changed) {
        [System.IO.File]::WriteAllLines($yamlPath, $newLines, (New-Object System.Text.UTF8Encoding($false)))
        Write-Host "  [OK] 已从 wanxiang_pro.custom.yaml 移除旧 Lua 拦截器挂载（保留 Ctrl+Shift+A 与默认开启）" -ForegroundColor Green
    } else {
        Write-Host "  [OK] wanxiang_pro.custom.yaml 已为原生模式" -ForegroundColor Green
    }
}

# 5. 启动原生融合版小狼毫服务
Write-Host "`n[5/5] 启动小狼毫服务..." -ForegroundColor Cyan
$dstExe = Join-Path $WeaselDir "WeaselServer.exe"
Start-Process "explorer.exe" -ArgumentList "`"$dstExe`""
Start-Sleep -Milliseconds 1200
$p = Get-Process WeaselServer -ErrorAction SilentlyContinue
if ($p) {
    Write-Host "  [OK] 原生融合版 WeaselServer.exe 已运行 (PID: $($p.Id))" -ForegroundColor Green
} else {
    Write-Host "  [提示] 请手动运行 $WeaselDir\start_service.bat" -ForegroundColor Yellow
}

Write-Host ""
Write-Host "============================================================" -ForegroundColor Green
Write-Host " 安装完成！下一步操作：" -ForegroundColor Green
Write-Host "  1. 新打开的软件（例如新开一个记事本/Excel）立即加载新版 Direct2D 融合窗口！" -ForegroundColor Cyan
Write-Host "  2. 已经打开的旧软件请重启一次即可加载新版 System32\weasel.dll" -ForegroundColor Yellow
Write-Host "  3. 右键小狼毫托盘 ->「AI 缓存校对设置」或点弹窗「⚙」即可配置模型" -ForegroundColor Cyan
Write-Host "  4. 如需一键还原原版小狼毫：管理员运行 rollback_server.ps1" -ForegroundColor Gray
Write-Host "============================================================" -ForegroundColor Green
