# Build patched WeaselServer.exe (x64 Release) for unified AI Buffer window
# Prerequisite:
#   1) Visual Studio 2022 Build Tools with "C++ ATL for latest v143 build tools (x86 & x64)"
#   2) Boost (set $env:BOOST_ROOT or let this script download Boost 1.84.0 into D:\dev\weasel\deps)
# Note: Only builds WeaselServer.exe (reuses existing rime.dll and weaselx64.dll — zero DLL injection risk!)

$ErrorActionPreference = "Stop"
$WeaselRoot = $PSScriptRoot
Set-Location $WeaselRoot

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

# 2. Verify librime 1.13.1 headers & ABI-exact x64 rime.lib (already pre-generated from installed rime.dll)
if (-not (Test-Path "$WeaselRoot\include\rime_api.h")) {
    Write-Host "[1/3] 正在下载 librime 1.13.1 头文件..." -ForegroundColor Cyan
    Invoke-WebRequest -Uri "https://raw.githubusercontent.com/rime/librime/1.13.1/src/rime_api.h" -OutFile "$WeaselRoot\include\rime_api.h"
    Invoke-WebRequest -Uri "https://raw.githubusercontent.com/rime/librime/1.13.1/src/rime_levers_api.h" -OutFile "$WeaselRoot\include\rime_levers_api.h"
}
if (-not (Test-Path "$WeaselRoot\lib64\rime.lib")) {
    throw "缺少 lib64\rime.lib，请确认已从 rime.dll 导出。"
}
Write-Host "[OK] librime headers + lib64\rime.lib 已就绪" -ForegroundColor Green

# 3. Ensure Boost (header + static libs for x64)
if (-not $env:BOOST_ROOT -or -not (Test-Path "$env:BOOST_ROOT\boost")) {
    $env:BOOST_ROOT = Join-Path $WeaselRoot "deps\boost_1_84_0"
}
if (-not (Test-Path "$env:BOOST_ROOT\boost")) {
    Write-Host "[2/3] 正在下载并编译 Boost 1.84.0 (仅 x64 所需静态库)..." -ForegroundColor Cyan
    $7z = "C:\Program Files\Rime\weasel-0.17.4\7z.exe"
    New-Item -ItemType Directory -Force -Path "$WeaselRoot\deps" | Out-Null
    $bArc = "$WeaselRoot\deps\boost_1_84_0.7z"
    if (-not (Test-Path $bArc)) {
        Invoke-WebRequest -Uri "https://archives.boost.io/release/1.84.0/source/boost_1_84_0.7z" -OutFile $bArc
    }
    & $7z x $bArc "-o$WeaselRoot\deps" -y | Out-Null
}
if (-not (Test-Path "$env:BOOST_ROOT\stage\lib\libboost_thread-vc143-mt-s-x64-1_84.lib") -or -not (Test-Path "$env:BOOST_ROOT\stage\lib\libboost_serialization-vc143-mt-s-x64-1_84.lib")) {
    Push-Location $env:BOOST_ROOT
    if (-not (Test-Path "b2.exe")) {
        cmd /c "`"$vsPath\VC\Auxiliary\Build\vcvars64.bat`" && bootstrap.bat"
    }
    $msvcVer = (Get-ChildItem "$vsPath\VC\Tools\MSVC" -Directory | Sort-Object Name -Descending | Select-Object -First 1).Name
    $clPath = ("$vsPath\VC\Tools\MSVC\$msvcVer\bin\Hostx64\x64\cl.exe") -replace "\\", "/"
    $vcvarsPath = ("$vsPath\VC\Auxiliary\Build\vcvars64.bat") -replace "\\", "/"
    $jamContent = "using msvc : 14.3 : `"$clPath`" : <setup>`"$vcvarsPath`" ;`n"
    [System.IO.File]::WriteAllText("$env:BOOST_ROOT\project-config.jam", $jamContent, (New-Object System.Text.UTF8Encoding($false)))
    $jobs = if ($env:NUMBER_OF_PROCESSORS) { $env:NUMBER_OF_PROCESSORS } else { "8" }
    .\b2.exe "-j$jobs" --with-serialization --with-thread --with-chrono --with-atomic --with-date_time --with-system --with-filesystem --with-regex define=BOOST_USE_WINAPI_VERSION=0x0603 toolset=msvc-14.3 architecture=x86 address-model=64 link=static runtime-link=static variant=release stage
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "Boost 编译失败" }
    Pop-Location
}

# 4. Generate weasel.props & build ONLY WeaselServer (x64 Release)
Write-Host "[3/3] 正在编译 WeaselServer.exe (x64 Release)..." -ForegroundColor Cyan
$env:PLATFORM_TOOLSET = "v143"
$env:VERSION_MAJOR = "0"
$env:VERSION_MINOR = "17"
$env:VERSION_PATCH = "4"
$env:PRODUCT_VERSION = "0.17.4.ai"
$env:FILE_VERSION = "0.17.4.1"
cscript.exe //nologo render.js weasel.props BOOST_ROOT PLATFORM_TOOLSET VERSION_MAJOR VERSION_MINOR VERSION_PATCH PRODUCT_VERSION FILE_VERSION

& $msbuild "$WeaselRoot\weasel.sln" /t:WeaselServer /p:Configuration=Release /p:Platform=x64 /m
if ($LASTEXITCODE -ne 0) { throw "MSBuild 编译 WeaselServer 失败" }

$builtExe = Join-Path $WeaselRoot "output\WeaselServer.exe"
Write-Host ""
Write-Host "==========================================================" -ForegroundColor Green
Write-Host " 编译成功！输出文件: $builtExe" -ForegroundColor Green
Write-Host " 安装方法（管理员命令行）：" -ForegroundColor Yellow
Write-Host "   1) `"C:\Program Files\Rime\weasel-0.17.4\stop_service.bat`"" -ForegroundColor White
Write-Host "   2) 备份原 WeaselServer.exe 为 WeaselServer.exe.bak" -ForegroundColor White
Write-Host "   3) 复制 $builtExe 覆盖到 C:\Program Files\Rime\weasel-0.17.4\" -ForegroundColor White
Write-Host "   4) `"C:\Program Files\Rime\weasel-0.17.4\start_service.bat`"" -ForegroundColor White
Write-Host "==========================================================" -ForegroundColor Green
