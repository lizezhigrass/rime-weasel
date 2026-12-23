# Rime Weasel · AI 中间缓存校对与统一候选窗口

基于 **Rime Weasel 0.17.4** 源码构建的 AI 中间缓存校对方案：隐藏原版小狼毫候选浮窗，将**实时拼音/候选词条**与**AI 错别字/润色缓冲区**合并为单一紧贴光标的悬浮窗口，支持后台静默查错、逐项确认、无损提交上屏。

## 架构概览

1. **补丁版 `WeaselServer.exe`**（`RimeWithWeasel/RimeWithWeasel.cpp`）
   - 当 `ai_buffer` 开启、非英文态且未处于缓冲框内部编辑态（`pass != 1`）时：
     - 隐藏原生 `WeaselPanel` 候选浮窗，杜绝双窗重叠；
     - 导出 TSF/IMM32 精确光标坐标到 `%APPDATA%\Rime\lua\ai_buffer_caret.txt`；
     - 每次按键同步导出官方 `RimeContext`（预编辑、候选词+注释、当前选中项、页码、`has_next`）到 `lua\ai_buffer_queue.jsonl`，完整继承翻页与导航功能。
2. **Rime Lua 拦截器**（`ai_buffer/ai_buffer.lua`）
   - 挂载于 `engine/processors/@before 0`，通过 `<0.1ms` 非阻塞文件追加与守护进程通信。
   - 候选态完整继承 Rime 原有选词/翻页/删字行为；非候选态接管标点、退格、空格/回车/Tab/Esc 审校交互。
3. **零依赖 Rust 原生后台守护进程（推荐）**（`ai_buffer_rs/` → 单文件 `ai_buffer_daemon.exe`，约 **888 KB**，静态 CRT，仅依赖 Windows 系统内置 DLL，**目标电脑无需安装 Python / VC++ 运行库**）
   - 拆分为两个 crate：
     - `crates/ai-buffer-core`：100% 跨平台核心库（配置/模型库、HTTP Keep-Alive + TLS 连接池、Unicode 字符级 Diff 对齐、状态机、IPC 协议），后续可直接复用于 Linux `fcitx5`。
     - `crates/ai-buffer-win`：Windows 原生 Per-Monitor DPI v2 双缓冲浮窗 + 原生设置窗 + 系统托盘图标（双击托盘图标打开设置，右键可切主题/退出）。
   - 同时保留旧版 `ai_buffer/ai_buffer_daemon.py` 作为 Python 参考实现。

### 编译零依赖 `ai_buffer_daemon.exe`

```powershell
cd ai_buffer_rs
cargo build --release --workspace
# 产出单文件：ai_buffer_rs\target\release\ai_buffer_daemon.exe (~888 KB)
```

目标 Windows 电脑只需将 `ai_buffer_daemon.exe`、`ai_buffer.lua`、`start_ai_buffer.vbs`、`open_ai_buffer_settings.vbs`、`install_ai_buffer_startup.bat` 和配置放入 `%APPDATA%\Rime\lua\`，运行 `install_ai_buffer_startup.bat` 即可，**完全免装 Python**！

## 快捷键说明

| 状态 | 按键 | 行为 |
| :--- | :--- | :--- |
| 任意 | `Ctrl+Shift+A` | 开启 / 关闭 AI 缓存校对模式 |
| 候选态（拼字中） | 原 Rime 全部按键 | 完整继承（选词进缓存、`-`/`=`/`PageUp`/`PageDown` 翻页、`Esc` 取消拼音等） |
| 非候选态（有建议） | `Space` | 采纳当前 `▸` 高亮建议并跳到下一条 |
| 非候选态（有建议） | `Enter` | 保留当前项原文并跳到下一条 |
| 非候选态（有建议） | `Tab` / `Shift+Tab` | 仅切换当前 `▸` 建议焦点 |
| 非候选态（全部处理完 / 无错） | `Space` 或 `Enter` | 将最终文本提交上屏到原光标位置 |
| 非候选态（未查错） | `Space` | 手动触发 AI 查错 |
| 非候选态 | `BackSpace` / `Ctrl+BackSpace` | 删除缓冲末尾字符 / 词 |
| 非候选态 | `Esc` | 清空缓冲区并隐藏窗口 |
| 非候选态 | `Ctrl+Shift+Enter` | 强制直接上屏当前缓冲原文 |
| 非候选态 | 点击缓冲文本框 / `Ctrl+Shift+E` | 光标进入缓冲区直接编辑（`Enter` 提交，`Esc` 退回原光标） |

## 编译与安装（Windows）

### 1. 编译补丁版 `WeaselServer.exe`
需要 Visual Studio 2022 Build Tools（勾选 **C++ ATL for latest v143 build tools (x86 & x64)**）：

```powershell
.\build_weasel_server.ps1
```

管理员 PowerShell 安装（自动备份原版 `WeaselServer.exe.bak`，随时可用 `.\rollback_server.ps1` 一键还原）：

```powershell
.\install_patched_server.ps1
```

### 2. 部署 Lua 与 Python 守护进程
1. 将 `ai_buffer/` 中的 `ai_buffer.lua`、`ai_buffer_daemon.py`、`start_ai_buffer.vbs`、`open_ai_buffer_settings.vbs`、`install_ai_buffer_startup.bat` 复制到 `%APPDATA%\Rime\lua\`。
2. 复制 `ai_buffer_config.example.json` 为 `%APPDATA%\Rime\lua\ai_buffer_config.json`，并通过双击 `open_ai_buffer_settings.vbs` 填入 API Key（或配置环境变量 `AI_BUFFER_API_KEY`）。
3. 参考 `ai_buffer/rime_patches/` 将开关与 processor 写入你的 `*.custom.yaml` 和 `default.custom.yaml`，右键小狼毫托盘图标 **重新部署**。
4. 运行 `install_ai_buffer_startup.bat` 启动后台守护进程并配置开机自启。

> ⚠️ 安全提示：切勿将包含真实 `api_key` 的 `ai_buffer_config.json` 提交到公开仓库（已在 `.gitignore` 中排除）。
