# 一键还原原版小狼毫（Program Files + System32/SysWOW64 weasel.dll），需管理员 PowerShell 运行
param(
    [string]$WeaselDir = ""
)

$ErrorActionPreference = "Stop"

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class Win32FileOpsRb {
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
        $cand = Get-ChildItem "C:\Program Files\Rime\weasel-*", "C:\Program Files (x86)\Rime\weasel-*" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | Select-Object -First 1
        $WeaselDir = if ($cand) { $cand.FullName } else { "C:\Program Files\Rime\weasel-0.18.0" }
    }
}

$sys64Dir = if ([Environment]::Is64BitOperatingSystem -and -not [Environment]::Is64BitProcess) {
    Join-Path $env:WINDIR "Sysnative"
} else {
    Join-Path $env:WINDIR "System32"
}
$sys32Dir = Join-Path $env:WINDIR "SysWOW64"

$stopBat = Join-Path $WeaselDir "stop_service.bat"
if (Test-Path $stopBat) { & $stopBat | Out-Null }
Start-Sleep -Milliseconds 600
Get-Process WeaselServer -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300

function Restore-FileSafe([string]$Bak, [string]$Dst) {
    if (-not (Test-Path $Bak)) { return }
    try {
        Copy-Item $Bak $Dst -Force -ErrorAction Stop
        Write-Host "  [已还原] $Dst" -ForegroundColor Green
    } catch {
        $oldMoved = "$Dst.old.$(Get-Date -Format 'yyyyMMddHHmmss')"
        Move-Item $Dst $oldMoved -Force
        Copy-Item $Bak $Dst -Force
        [Win32FileOpsRb]::MoveFileEx($oldMoved, $null, [Win32FileOpsRb]::MOVEFILE_DELAY_UNTIL_REBOOT) | Out-Null
        Write-Host "  [已热还原] $Dst（旧副本将在重启后清理）" -ForegroundColor Yellow
    }
}

Restore-FileSafe (Join-Path $WeaselDir "WeaselServer.exe.bak") (Join-Path $WeaselDir "WeaselServer.exe")
Restore-FileSafe (Join-Path $WeaselDir "weaselx64.dll.bak")    (Join-Path $WeaselDir "weaselx64.dll")
Restore-FileSafe (Join-Path $WeaselDir "weasel.dll.bak")       (Join-Path $WeaselDir "weasel.dll")
Restore-FileSafe (Join-Path $WeaselDir "weaselx64.dll.bak")    (Join-Path $sys64Dir "weasel.dll")
Restore-FileSafe (Join-Path $WeaselDir "weasel.dll.bak")       (Join-Path $sys32Dir "weasel.dll")

foreach ($extra in @("ai_buffer_ffi.dll", "ai_buffer_settings.exe")) {
    $p = Join-Path $WeaselDir $extra
    if (Test-Path $p) { Remove-Item $p -Force -ErrorAction SilentlyContinue }
}

$dstExe = Join-Path $WeaselDir "WeaselServer.exe"
Start-Process "explorer.exe" -ArgumentList "`"$dstExe`""
Write-Host "[已还原] $WeaselDir 与 System32/SysWOW64 原版小狼毫已恢复并启动。" -ForegroundColor Green
