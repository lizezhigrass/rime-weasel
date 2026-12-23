@echo off
chcp 65001 >nul
echo ==========================================
echo   Rime AI 缓存校对后台服务 - 安装与自启配置
echo ==========================================

set "EXE_SRC=%~dp0ai_buffer_daemon.exe"
set "VBS_SRC=%~dp0start_ai_buffer.vbs"
set "STARTUP_DIR=%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup"
set "VBS_DST=%STARTUP_DIR%\RimeAIBufferDaemon.vbs"

if exist "%EXE_SRC%" (
    echo [模式] 检测到零依赖原生版 ai_buffer_daemon.exe（无需安装 Python）
) else (
    echo [模式] 未检测到 ai_buffer_daemon.exe，将回退至 Python 版
)

if not exist "%VBS_SRC%" (
    echo [错误] 未找到 "%VBS_SRC%"，请确保本脚本位于 Rime\lua 目录下！
    pause
    exit /b 1
)

echo [1/2] 正在写入开机自启项...
copy /y "%VBS_SRC%" "%VBS_DST%" >nul
echo       已复制到: "%VBS_DST%"

echo [2/2] 正在启动后台 AI 缓存校对守护进程...
if exist "%EXE_SRC%" (
    start "" "%EXE_SRC%"
) else (
    wscript.exe "%VBS_SRC%"
)

echo.
echo [完成] 后台 AI 缓存校对服务已启动并设为开机自启！
echo        双击系统托盘图标可打开设置，按 Ctrl+Shift+A 开启/关闭校对模式。
timeout /t 3
