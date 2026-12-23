# Rime 小狼毫 · AI 缓存校对（Rust 零依赖原生版）一键升级 / 部署脚本
# 特点：
#   1) 以普通用户运行，自动定位当前用户的 %APPDATA%\Rime\lua，绝不写错用户目录
#   2) 自动停止旧版 Python / 旧版 Rust 守护进程
#   3) 100% 保留目标电脑现有的 ai_buffer_config.json（绝不覆盖已有 API Key）
#   4) 对比 WeaselServer.exe 哈希：若需更新才弹出一次 UAC 管理员授权并自动备份原版
#   5) 更新开机自启项并立即启动零依赖 ai_buffer_daemon.exe（目标机免装 Python）

param(
    [switch]$SkipWeaselServer,
    [switch]$NoStartup,
    [switch]$NoPause
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
$RimeDir = Join-Path $env:APPDATA "Rime"
$LuaDir = Join-Path $RimeDir "lua"

function Write-Step($msg) { Write-Host $msg -ForegroundColor Cyan }
function Write-Ok($msg)   { Write-Host "  [OK] $msg" -ForegroundColor Green }
function Write-Warn($msg) { Write-Host "  [提示] $msg" -ForegroundColor Yellow }

function Find-FirstExisting([string[]]$Candidates) {
    foreach ($p in $Candidates) {
        if ($p -and (Test-Path $p)) { return $p }
    }
    return $null
}

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  Rime 小狼毫 · AI 缓存校对 (Rust 零依赖版) 一键升级脚本" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan

# 0. 定位所需安装包文件（兼容 Git 仓库目录 & 精简便携升级包目录）
$SrcDaemonExe = Find-FirstExisting @(
    (Join-Path $Root "ai_buffer\ai_buffer_daemon.exe"),
    (Join-Path $Root "ai_buffer_rs\target\release\ai_buffer_daemon.exe"),
    (Join-Path $Root "ai_buffer_daemon.exe")
)
$SrcLua = Find-FirstExisting @(
    (Join-Path $Root "ai_buffer\ai_buffer.lua"),
    (Join-Path $Root "lua\ai_buffer.lua"),
    (Join-Path $Root "ai_buffer.lua")
)
$SrcAiDir = if ($SrcLua) { Split-Path -Parent $SrcLua } else { Join-Path $Root "ai_buffer" }
$SrcWeaselExe = Find-FirstExisting @(
    (Join-Path $Root "output\WeaselServer.exe"),
    (Join-Path $Root "WeaselServer.exe")
)

if (-not $SrcDaemonExe) {
    throw "未找到 ai_buffer_daemon.exe！请先运行 pack_upgrade_bundle.ps1 打包，或在 ai_buffer_rs 下运行 cargo build --release。"
}
if (-not $SrcLua) {
    throw "未找到 ai_buffer.lua！"
}

# 1. 停止所有旧版守护进程（兼容旧 Python 版 & 旧 Rust 版）
Write-Step "`n[1/5] 停止旧版 AI 缓存守护进程..."
New-Item -ItemType Directory -Force -Path $LuaDir | Out-Null

$PidFile = Join-Path $LuaDir "ai_buffer_daemon.pid"
if (Test-Path $PidFile) {
    $oldPid = (Get-Content $PidFile -ErrorAction SilentlyContinue | Select-Object -First 1)
    if ($oldPid -and $oldPid.Trim() -match '^\d+$') {
        Stop-Process -Id ([int]$oldPid.Trim()) -Force -ErrorAction SilentlyContinue
    }
}
Get-Process ai_buffer_daemon -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name='pythonw.exe' OR Name='python.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -match 'ai_buffer_daemon\.py' } |
    ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 400
Write-Ok "旧进程已清理"

# 2. 更新 %APPDATA%\Rime\lua 下所有运行文件（保护已有 ai_buffer_config.json）
Write-Step "`n[2/5] 升级 Rime\lua 守护程序与 Lua 拦截器..."
Copy-Item $SrcDaemonExe (Join-Path $LuaDir "ai_buffer_daemon.exe") -Force
Copy-Item $SrcLua (Join-Path $LuaDir "ai_buffer.lua") -Force
Write-Ok "已更新 ai_buffer_daemon.exe ($([math]::Round((Get-Item $SrcDaemonExe).Length/1KB, 1)) KB) 与 ai_buffer.lua"

foreach ($extra in @("start_ai_buffer.vbs", "open_ai_buffer_settings.vbs", "install_ai_buffer_startup.bat", "ai_buffer_config.example.json")) {
    $f = Join-Path $SrcAiDir $extra
    if (Test-Path $f) {
        Copy-Item $f (Join-Path $LuaDir $extra) -Force
    }
}

$UserCfg = Join-Path $LuaDir "ai_buffer_config.json"
$ExampleCfg = Join-Path $SrcAiDir "ai_buffer_config.example.json"
if (Test-Path $UserCfg) {
    Write-Ok "检测到已有 ai_buffer_config.json，已完整保留你的模型与 API Key 配置"
} elseif (Test-Path $ExampleCfg) {
    Copy-Item $ExampleCfg $UserCfg -Force
    Write-Warn "首次安装：已生成默认 ai_buffer_config.json，稍后请双击托盘图标填入 API Key"
}

# 清理队列与状态文件（无 BOM UTF-8）
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText((Join-Path $LuaDir "ai_buffer_queue.jsonl"), "", $utf8NoBom)
[System.IO.File]::WriteAllText((Join-Path $LuaDir "ai_buffer_state.txt"), "pass=0 buf=0 pend=0`n", $utf8NoBom)

# 3. 更新开机自启项（切换到自动优先启动 Rust 原生 exe）
Write-Step "`n[3/5] 更新开机自启配置..."
$StartupVbs = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Startup\RimeAIBufferDaemon.vbs"
$LocalStartVbs = Join-Path $LuaDir "start_ai_buffer.vbs"
if (-not $NoStartup -and (Test-Path $LocalStartVbs)) {
    Copy-Item $LocalStartVbs $StartupVbs -Force
    Write-Ok "开机自启已更新至原生版（无需 Python）: $StartupVbs"
} else {
    Write-Warn "已跳过开机自启写入"
}

# 4. 检查并按需升级补丁版 WeaselServer.exe（仅在哈希不一致时请求一次 UAC 管理员权限）
Write-Step "`n[4/5] 检查小狼毫 WeaselServer.exe 补丁版本..."
if ($SkipWeaselServer) {
    Write-Warn "已按参数跳过 WeaselServer.exe 升级"
} elseif (-not $SrcWeaselExe) {
    Write-Warn "升级包中未包含 WeaselServer.exe，已跳过（仅升级了 Lua 与后台守护进程）"
} else {
    # 自动探测小狼毫安装目录
    $WeaselDir = $null
    $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot
    if (-not $regDir) { $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot }
    if ($regDir -and (Test-Path (Join-Path $regDir "WeaselServer.exe"))) {
        $WeaselDir = $regDir
    } else {
        $candDirs = Get-ChildItem "C:\Program Files\Rime\weasel-*", "C:\Program Files (x86)\Rime\weasel-*" -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending
        foreach ($d in $candDirs) {
            if (Test-Path (Join-Path $d.FullName "WeaselServer.exe")) {
                $WeaselDir = $d.FullName
                break
            }
        }
    }

    if (-not $WeaselDir) {
        Write-Warn "未自动找到小狼毫安装目录，请手动运行 install_patched_server.ps1"
    } else {
        $DstWeaselExe = Join-Path $WeaselDir "WeaselServer.exe"
        $dirVer = $null
        if ((Split-Path -Leaf $WeaselDir) -match '^weasel-(\d+\.\d+\.\d+)') { $dirVer = $matches[1] }
        $srcVer = $null
        $srcVerInfo = (Get-Item $SrcWeaselExe).VersionInfo
        if ($srcVerInfo.ProductVersion -match '^(\d+\.\d+\.\d+)') { $srcVer = $matches[1] }
        elseif ($srcVerInfo.FileVersion -match '^(\d+\.\d+\.\d+)') { $srcVer = $matches[1] }
        else {
            $b = [System.IO.File]::ReadAllBytes($SrcWeaselExe)
            $t = [System.Text.Encoding]::Unicode.GetString($b)
            $hits = @([regex]::Matches($t, 'ProductVersion\x00+(0\.\d+\.\d+)|(?<!\d)(0\.\d+\.\d+)\.ai') | ForEach-Object {
                if ($_.Groups[1].Success) { $_.Groups[1].Value } else { $_.Groups[2].Value }
            } | Select-Object -Unique)
            if ($hits.Count -gt 0) { $srcVer = $hits[0] }
            else {
                $fb = @([regex]::Matches($t, '(?<!\d)(0\.\d+\.\d+)(?!\.\d)') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
                if ($fb.Count -eq 1) { $srcVer = $fb[0] }
            }
        }

        if ($dirVer -and $srcVer -and ($dirVer -ne $srcVer)) {
            Write-Warn "检测到版本不匹配：补丁版 WeaselServer.exe 为 $srcVer，但本机小狼毫为 $dirVer ($WeaselDir)！"
            Write-Warn "已自动跳过 WeaselServer.exe 覆盖，避免触发 Boost IPC input stream error 报错。"
            Write-Warn "请使用对应 $dirVer 分支重新编译后再升级。"
        } else {
            $hSrc = (Get-FileHash $SrcWeaselExe -Algorithm SHA256).Hash
            $hDst = (Get-FileHash $DstWeaselExe -Algorithm SHA256).Hash
            if ($hSrc -eq $hDst) {
                Write-Ok "WeaselServer.exe 已是最新补丁版，无需重启小狼毫服务"
            } else {
                Write-Host "  发现新版 WeaselServer.exe，将自动备份原版并覆盖更新到: $WeaselDir" -ForegroundColor Yellow
                $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
                $installScript = Join-Path $Root "install_patched_server.ps1"
                if (-not (Test-Path $installScript)) {
                    throw "缺少 install_patched_server.ps1，无法自动替换 WeaselServer.exe"
                }
                if ($isAdmin) {
                    & $installScript -WeaselDir $WeaselDir -SourceExe $SrcWeaselExe
                } else {
                    Write-Host "  正在请求管理员权限（UAC）以替换 Program Files 中的 WeaselServer.exe..." -ForegroundColor Yellow
                    $argList = "-NoProfile -ExecutionPolicy Bypass -File `"$installScript`" -WeaselDir `"$WeaselDir`" -SourceExe `"$SrcWeaselExe`""
                    $proc = Start-Process powershell.exe -Verb RunAs -ArgumentList $argList -Wait -PassThru
                    if ($proc.ExitCode -ne 0) {
                        Write-Warn "WeaselServer.exe 替换未完成（退出码 $($proc.ExitCode)），可稍后手动以管理员身份运行 install_patched_server.ps1"
                    } else {
                        Write-Ok "补丁版 WeaselServer.exe 升级并重启成功"
                    }
                }
            }
        }
    }
}

# 5. 检查 Rime YAML 挂载并启动新守护进程
Write-Step "`n[5/5] 启动新版 Rust 守护进程并检查 Rime 挂载配置..."
$ExeLive = Join-Path $LuaDir "ai_buffer_daemon.exe"
Start-Process -FilePath $ExeLive
Start-Sleep -Milliseconds 1000
$running = Get-Process ai_buffer_daemon -ErrorAction SilentlyContinue | Select-Object -First 1
if ($running) {
    Write-Ok "ai_buffer_daemon.exe 已运行 (PID: $($running.Id), 内存: $([math]::Round($running.WorkingSet64/1MB, 1)) MB)"
} else {
    Write-Warn "未检测到 ai_buffer_daemon.exe 进程，请手动双击 $ExeLive 启动"
}

$hooked = $false
$customYamls = Get-ChildItem (Join-Path $RimeDir "*.custom.yaml") -ErrorAction SilentlyContinue
foreach ($y in $customYamls) {
    if (Select-String -Path $y.FullName -Pattern 'lua_processor@\*ai_buffer' -Quiet -ErrorAction SilentlyContinue) {
        $hooked = $true
        Write-Ok "已检测到 Rime 方案挂载: $($y.Name)"
        break
    }
}
if (-not $hooked) {
    Write-Warn "尚未在 *.custom.yaml 中检测到 lua_processor@*ai_buffer 挂载！"
    Write-Host "  请参考 ai_buffer\rime_patches\ 中的 YAML 片段，合并到你的方案补丁文件后重新部署。" -ForegroundColor Yellow
}

Write-Host ""
Write-Host "============================================================" -ForegroundColor Green
Write-Host " 升级完成！最后一步：" -ForegroundColor Green
Write-Host "   1) 右键任务栏右下角「小狼毫」图标 -> 点击「重新部署」" -ForegroundColor White
Write-Host "   2) 双击托盘中的 AI 缓存图标可随时打开独立设置 / 切换主题" -ForegroundColor White
Write-Host "   3) 按 Ctrl+Shift+A 开启/关闭 AI 缓存校对模式" -ForegroundColor White
Write-Host "============================================================" -ForegroundColor Green

if (-not $NoPause) {
    Write-Host ""
    Read-Host "按回车键关闭窗口"
}
