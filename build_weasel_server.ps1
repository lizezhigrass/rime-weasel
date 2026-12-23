# Build patched WeaselServer.exe (x64 Release) for Weasel 0.18.0 + unified AI Buffer window
# Prerequisite:
#   1) Visual Studio 2022 Build Tools with "C++ ATL for latest v143 build tools (x86 & x64)"
#   2) Boost static x64 Release libs (set $env:BOOST_ROOT or reuse D:\Boost\boost_1_86_0 / deps\boost_1_84_0)
# Note: Only builds WeaselServer.exe (reuses installed rime.dll and weaselx64.dll).
#       IMPORTANT: Must match the installed Weasel version (0.18.0) to avoid Boost IPC serialization errors!

param(
    [string]$LibrimeTag = "1.18.0",
    [string]$TargetWeaselDir = ""
)

$ErrorActionPreference = "Stop"
$WeaselRoot = $PSScriptRoot
Set-Location $WeaselRoot

# 0. Locate target Weasel installation (default: registry WeaselRoot or weasel-0.18.0)
if (-not $TargetWeaselDir) {
    $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot
    if (-not $regDir) { $regDir = (Get-ItemProperty "HKLM:\SOFTWARE\Rime\Weasel" -ErrorAction SilentlyContinue).WeaselRoot }
    if ($regDir -and (Test-Path (Join-Path $regDir "rime.dll"))) {
        $TargetWeaselDir = $regDir
    } else {
        $TargetWeaselDir = "C:\Program Files\Rime\weasel-0.18.0"
    }
}

# 1. Verify VS 2022 + ATL
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.ATL -property installationPath
if (-not $vsPath) {
    Write-Host ""
    Write-Host "[缺少组件] Visual Studio 2022 Build Tools 尚未安装 C++ ATL 组件！" -ForegroundColor Red
    Write-Host "请打开 Visual Studio Installer -> 修改 -> 单个组件 -> 勾选：" -ForegroundColor Yellow
    Write-Host "  [x] 适用于最新 v143 生成工具的 C++ ATL (x86 和 x64)" -ForegroundColor Cyan
    Write-Host "安装完成后重新运行本脚本即可自动编译 WeaselServer.exe。" -ForegroundColor Yellow
    exit 1
}
$msbuild = Join-Path $vsPath "MSBuild\Current\Bin\MSBuild.exe"
Write-Host "[OK] VS2022 + ATL: $vsPath" -ForegroundColor Green

# 2. Verify librime headers & ABI-exact x64 rime.lib
if (-not (Test-Path "$WeaselRoot\include\rime_api.h")) {
    Write-Host "[1/3] 正在下载 librime $LibrimeTag 头文件..." -ForegroundColor Cyan
    Invoke-WebRequest -Uri "https://raw.githubusercontent.com/rime/librime/$LibrimeTag/src/rime_api.h" -OutFile "$WeaselRoot\include\rime_api.h" -UseBasicParsing
    Invoke-WebRequest -Uri "https://raw.githubusercontent.com/rime/librime/$LibrimeTag/src/rime_levers_api.h" -OutFile "$WeaselRoot\include\rime_levers_api.h" -UseBasicParsing
}
if (-not (Test-Path "$WeaselRoot\lib64\rime.lib")) {
    $rimeDll = Join-Path $TargetWeaselDir "rime.dll"
    if (-not (Test-Path $rimeDll)) {
        throw "缺少 lib64\rime.lib，且未找到 $rimeDll 用于导出导入库。"
    }
    Write-Host "[1/3] 正在从 $rimeDll 生成 ABI 精确匹配的 lib64\rime.lib..." -ForegroundColor Cyan
    $vcvars = Join-Path $vsPath "VC\Auxiliary\Build\vcvars64.bat"
    $defPath = Join-Path $WeaselRoot "lib64\rime.def"
    $libPath = Join-Path $WeaselRoot "lib64\rime.lib"
    $exportsOut = cmd /c "`"$vcvars`" >nul && dumpbin /nologo /exports `"$rimeDll`""
    $symbols = @()
    foreach ($line in $exportsOut) {
        if ($line -match '^\s+\d+\s+[0-9A-Fa-f]+\s+[0-9A-Fa-f]+\s+(\S+)') {
            $symbols += $matches[1]
        }
    }
    if ($symbols.Count -eq 0) { throw "未能从 $rimeDll 解析出导出符号。" }
    $defLines = @("LIBRARY rime", "EXPORTS") + ($symbols | ForEach-Object { "    $_" })
    [System.IO.File]::WriteAllLines($defPath, $defLines, (New-Object System.Text.UTF8Encoding($false)))
    cmd /c "`"$vcvars`" >nul && lib /nologo /def:`"$defPath`" /out:`"$libPath`" /machine:x64"
    if ($LASTEXITCODE -ne 0) { throw "生成 lib64\rime.lib 失败。" }
    Remove-Item $defPath, (Join-Path $WeaselRoot "lib64\rime.exp") -ErrorAction SilentlyContinue
}
Write-Host "[OK] librime headers + lib64\rime.lib 已就绪" -ForegroundColor Green

# 3. Ensure Boost (header + static x64 Release libs)
if (-not $env:BOOST_ROOT -or -not (Test-Path "$env:BOOST_ROOT\boost")) {
    $userBoost = [Environment]::GetEnvironmentVariable("BOOST_ROOT", "User")
    $candidates = @($userBoost, "D:\Boost\boost_1_86_0", (Join-Path $WeaselRoot "deps\boost_1_84_0"))
    foreach ($c in $candidates) {
        if ($c -and (Test-Path (Join-Path $c "boost"))) {
            $env:BOOST_ROOT = $c
            break
        }
    }
}
if (-not $env:BOOST_ROOT -or -not (Test-Path "$env:BOOST_ROOT\boost")) {
    $env:BOOST_ROOT = Join-Path $WeaselRoot "deps\boost_1_84_0"
    Write-Host "[2/3] 正在下载并解压 Boost 1.84.0..." -ForegroundColor Cyan
    $7z = Join-Path $TargetWeaselDir "7z.exe"
    if (-not (Test-Path $7z)) {
        $7zCmd = Get-Command 7z -ErrorAction SilentlyContinue
        if ($7zCmd) { $7z = $7zCmd.Source } else { throw "未找到 7z.exe 用于解压 Boost。" }
    }
    New-Item -ItemType Directory -Force -Path "$WeaselRoot\deps" | Out-Null
    $bArc = "$WeaselRoot\deps\boost_1_84_0.7z"
    if (-not (Test-Path $bArc)) {
        Invoke-WebRequest -Uri "https://archives.boost.io/release/1.84.0/source/boost_1_84_0.7z" -OutFile $bArc -UseBasicParsing
    }
    & $7z x $bArc "-o$WeaselRoot\deps" -y | Out-Null
}
$stageLib = Join-Path $env:BOOST_ROOT "stage\lib"
$hasThread = Test-Path (Join-Path $stageLib "libboost_thread-vc143-mt-s-x64-*.lib")
$hasSer = Test-Path (Join-Path $stageLib "libboost_serialization-vc143-mt-s-x64-*.lib")
if (-not $hasThread -or -not $hasSer) {
    Write-Host "[2/3] 正在编译 Boost 静态 x64 Release 库 ($env:BOOST_ROOT)..." -ForegroundColor Cyan
    $vcvars = Join-Path $vsPath "VC\Auxiliary\Build\vcvars64.bat"
    $jobs = if ($env:NUMBER_OF_PROCESSORS) { $env:NUMBER_OF_PROCESSORS } else { "8" }
    Push-Location $env:BOOST_ROOT
    if (-not (Test-Path "b2.exe")) {
        cmd /c "`"$vcvars`" && bootstrap.bat"
    }
    cmd /c "`"$vcvars`" && b2.exe -j$jobs --with-serialization --with-thread --with-chrono --with-atomic --with-date_time --with-system --with-filesystem --with-regex define=BOOST_USE_WINAPI_VERSION=0x0603 toolset=msvc-14.3 architecture=x86 address-model=64 link=static runtime-link=static variant=release stage"
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "Boost 编译失败" }
    Pop-Location
}
Write-Host "[OK] Boost static x64 Release libs: $env:BOOST_ROOT" -ForegroundColor Green

# 4. Generate weasel.props & build ONLY WeaselServer (x64 Release)
Write-Host "[3/3] 正在编译 WeaselServer.exe (0.18.0 x64 Release)..." -ForegroundColor Cyan
$env:PLATFORM_TOOLSET = "v143"
$env:VERSION_MAJOR = "0"
$env:VERSION_MINOR = "18"
$env:VERSION_PATCH = "0"
$env:PRODUCT_VERSION = "0.18.0.ai"
$env:FILE_VERSION = "0.18.0.1"
cscript.exe //nologo render.js weasel.props BOOST_ROOT PLATFORM_TOOLSET VERSION_MAJOR VERSION_MINOR VERSION_PATCH PRODUCT_VERSION FILE_VERSION

& $msbuild "$WeaselRoot\weasel.sln" /t:WeaselServer /p:Configuration=Release /p:Platform=x64 /m
if ($LASTEXITCODE -ne 0) { throw "MSBuild 编译 WeaselServer 失败" }

$builtExe = Join-Path $WeaselRoot "output\WeaselServer.exe"
Write-Host ""
Write-Host "==========================================================" -ForegroundColor Green
Write-Host " 编译成功！输出文件: $builtExe" -ForegroundColor Green
Write-Host " 适用版本: Weasel 0.18.0" -ForegroundColor Cyan
Write-Host " 安装方法（管理员 PowerShell）：" -ForegroundColor Yellow
Write-Host "   .\install_patched_server.ps1" -ForegroundColor White
Write-Host "==========================================================" -ForegroundColor Green
