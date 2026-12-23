#!/usr/bin/env bash
# ==============================================================================
# Rime Fcitx5 · AI 缓存校对 (Rust FFI + classicui 三段式卡片) Linux 一键迁移/部署脚本
#
# 支持三种模式：
#   1) 全自动源码编译部署（适用任意 Linux 发行版 / 任意 fcitx5 版本）：
#        bash install_ai_buffer_linux.sh
#   2) 快速二进制迁移（同系统/同 fcitx5 版本免编译，秒级完成）：
#        bash install_ai_buffer_linux.sh --bundle /path/to/bundle
#   3) 导出当前机器的免编译迁移包（不含任何 API Key）：
#        bash install_ai_buffer_linux.sh --export-bundle /tmp/ai_buffer_linux_bundle
#   4) 一键回滚原版 fcitx5 插件：
#        bash install_ai_buffer_linux.sh --rollback
# ==============================================================================
set -euo pipefail

REPO_URL="${AI_BUFFER_REPO:-https://github.com/lizezhigrass/rime-weasel.git}"
REPO_BRANCH="${AI_BUFFER_BRANCH:-feat/ai-buffer-0.17.4}"
MODE="auto"
BUNDLE_DIR=""
EXPORT_DIR=""
SKIP_DEPS=0
HOLD_APT=0
TARGET_USER=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bundle)        MODE="bundle"; BUNDLE_DIR="${2:-}"; shift 2 ;;
        --source)        MODE="source"; shift ;;
        --export-bundle) MODE="export"; EXPORT_DIR="${2:-}"; shift 2 ;;
        --rollback)      MODE="rollback"; shift ;;
        --skip-deps)     SKIP_DEPS=1; shift ;;
        --hold-apt)      HOLD_APT=1; shift ;;
        --user)          TARGET_USER="${2:-}"; shift 2 ;;
        -h|--help)
            sed -n '2,16p' "$0"
            exit 0
            ;;
        *)
            echo "[错误] 未知参数: $1" >&2; exit 1 ;;
    esac
done

# 确定桌面目标用户与家目录（兼容 sudo / Docker root / 普通用户）
if [[ -z "$TARGET_USER" ]]; then
    if [[ -n "${SUDO_USER:-}" && "${SUDO_USER}" != "root" ]]; then
        TARGET_USER="$SUDO_USER"
    elif [[ "$(id -u)" -eq 0 ]]; then
        FCITX_OWNER="$(ps -eo user=,comm= | awk '$2=="fcitx5"{print $1; exit}' || true)"
        if [[ -n "$FCITX_OWNER" && "$FCITX_OWNER" != "root" ]]; then
            TARGET_USER="$FCITX_OWNER"
        elif id -u abc >/dev/null 2>&1; then
            TARGET_USER="abc"
        else
            TARGET_USER="root"
        fi
    else
        TARGET_USER="$(id -un)"
    fi
fi

TARGET_HOME="$(getent passwd "$TARGET_USER" | cut -d: -f6)"
if [[ -z "$TARGET_HOME" ]]; then
    TARGET_HOME="${HOME:-/root}"
fi
RIME_DIR="$TARGET_HOME/.local/share/fcitx5/rime"
LUA_DIR="$RIME_DIR/lua"

# 定位 fcitx5 插件目录
FCITX_PLUGIN_DIR=""
for d in \
    /usr/lib/x86_64-linux-gnu/fcitx5 \
    /usr/lib/aarch64-linux-gnu/fcitx5 \
    /usr/lib64/fcitx5 \
    /usr/lib/fcitx5; do
    if [[ -f "$d/librime.so" ]]; then
        FCITX_PLUGIN_DIR="$d"
        break
    fi
done
if [[ -z "$FCITX_PLUGIN_DIR" ]]; then
    echo "[错误] 未找到已安装的 fcitx5-rime (librime.so)，请先安装 fcitx5 与 fcitx5-rime！" >&2
    exit 1
fi

run_root() {
    if [[ "$(id -u)" -eq 0 ]]; then
        "$@"
    else
        sudo "$@"
    fi
}

run_as_target() {
    if [[ "$(id -un)" == "$TARGET_USER" ]]; then
        bash -c "$1"
    else
        su -s /bin/bash "$TARGET_USER" -c "$1"
    fi
}

FCITX_VER="$(fcitx5 --version 2>/dev/null | head -n 1 | tr -d '[:space:]' || true)"
RIME_ADDON_VER=""
if command -v dpkg-query >/dev/null 2>&1; then
    RIME_ADDON_VER="$(dpkg-query -W -f='${Version}\n' fcitx5-rime 2>/dev/null | sed 's/-.*//' || true)"
elif command -v pacman >/dev/null 2>&1; then
    RIME_ADDON_VER="$(pacman -Q fcitx5-rime 2>/dev/null | awk '{print $2}' | sed 's/-.*//' || true)"
elif command -v rpm >/dev/null 2>&1; then
    RIME_ADDON_VER="$(rpm -q --qf '%{VERSION}\n' fcitx5-rime 2>/dev/null || true)"
fi
RIME_ADDON_VER="${RIME_ADDON_VER:-5.1.13}"

echo "============================================================"
echo " Rime Fcitx5 · AI 缓存校对 Linux 迁移/部署脚本"
echo " 目标用户: $TARGET_USER ($TARGET_HOME)"
echo " Fcitx5 版本: ${FCITX_VER:-unknown} | fcitx5-rime: $RIME_ADDON_VER"
echo " 插件目录: $FCITX_PLUGIN_DIR"
echo "============================================================"

# ------------------------------------------------------------------------------
# 模式：导出当前机器的免编译迁移包（不含任何 API Key）
# ------------------------------------------------------------------------------
if [[ "$MODE" == "export" ]]; then
    [[ -n "$EXPORT_DIR" ]] || { echo "[错误] 请指定导出目录，如 --export-bundle /tmp/bundle" >&2; exit 1; }
    mkdir -p "$EXPORT_DIR"
    for f in /usr/local/lib/libai_buffer_ffi.so "$FCITX_PLUGIN_DIR/libclassicui.so" "$FCITX_PLUGIN_DIR/librime.so" /usr/local/bin/ai-buffer-settings; do
        [[ -f "$f" ]] || { echo "[错误] 缺少文件: $f" >&2; exit 1; }
        cp -a "$f" "$EXPORT_DIR/"
    done
    cat > "$EXPORT_DIR/manifest.env" <<EOF
FCITX_VER=$FCITX_VER
RIME_ADDON_VER=$RIME_ADDON_VER
ARCH=$(uname -m)
EOF
    if [[ -f /usr/local/include/ai_buffer_ffi.h ]]; then
        cp -a /usr/local/include/ai_buffer_ffi.h "$EXPORT_DIR/"
    fi
    cp -a "$0" "$EXPORT_DIR/install_ai_buffer_linux.sh" 2>/dev/null || true
    chmod +x "$EXPORT_DIR/install_ai_buffer_linux.sh" 2>/dev/null || true
    echo "[完成] 免编译迁移包已导出到: $EXPORT_DIR（不含任何 API Key）"
    ls -lh "$EXPORT_DIR"
    exit 0
fi

# ------------------------------------------------------------------------------
# 模式：一键回滚原版插件
# ------------------------------------------------------------------------------
restart_fcitx5() {
    local old_pid env_file
    old_pid="$(pgrep -u "$TARGET_USER" -x fcitx5 | head -n 1 || true)"
    env_file="/tmp/fcitx5_ai_env_${TARGET_USER}.sh"
    if [[ -n "$old_pid" && -r "/proc/$old_pid/environ" ]]; then
        tr '\0' '\n' < "/proc/$old_pid/environ" \
            | grep -E '^(HOME|USER|DISPLAY|WAYLAND_DISPLAY|XDG_RUNTIME_DIR|XDG_SESSION_TYPE|DBUS_SESSION_BUS_ADDRESS|LANG|LC_ALL|GTK_IM_MODULE|QT_IM_MODULE|XMODIFIERS)=' \
            | sed 's/^/export /' > "$env_file"
        chmod 644 "$env_file"
    fi

    if [[ -n "$old_pid" ]]; then
        kill "$old_pid" || true
        sleep 1
    fi

    if command -v rime_deployer >/dev/null 2>&1 && [[ -d "$RIME_DIR" ]]; then
        echo "[Rime] 正在重建方案缓存 (rime_deployer)..."
        run_as_target "rime_deployer --build '$RIME_DIR' /usr/share/rime-data '$RIME_DIR/build'" 2>&1 | tail -n 8 || true
    fi

    if [[ -s "$env_file" ]]; then
        run_as_target "source '$env_file'; setsid /usr/bin/fcitx5 -d >/tmp/fcitx5_ai.log 2>&1 </dev/null &"
    else
        run_as_target "setsid /usr/bin/fcitx5 -d >/tmp/fcitx5_ai.log 2>&1 </dev/null &"
    fi
    sleep 2
    local new_pid
    new_pid="$(pgrep -u "$TARGET_USER" -x fcitx5 | head -n 1 || true)"
    if [[ -n "$new_pid" ]]; then
        echo "[OK] fcitx5 已重启运行 (PID: $new_pid)"
    else
        echo "[提示] 未自动拉起 fcitx5，请在桌面手动运行 fcitx5 -r -d"
    fi
}

if [[ "$MODE" == "rollback" ]]; then
    if [[ -f "$FCITX_PLUGIN_DIR/libclassicui.so.orig" ]]; then
        run_root cp -a "$FCITX_PLUGIN_DIR/libclassicui.so.orig" "$FCITX_PLUGIN_DIR/libclassicui.so"
        echo "[OK] 已还原 libclassicui.so"
    fi
    if [[ -f "$FCITX_PLUGIN_DIR/librime.so.orig" ]]; then
        run_root cp -a "$FCITX_PLUGIN_DIR/librime.so.orig" "$FCITX_PLUGIN_DIR/librime.so"
        echo "[OK] 已还原 librime.so"
    fi
    restart_fcitx5
    exit 0
fi

# 自动探测脚本同级目录是否存在兼容的预编译包
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [[ "$MODE" == "auto" ]]; then
    if [[ -f "$SCRIPT_DIR/libai_buffer_ffi.so" && -f "$SCRIPT_DIR/libclassicui.so" && -f "$SCRIPT_DIR/librime.so" ]]; then
        BUNDLE_DIR="$SCRIPT_DIR"
        MODE="bundle"
    elif [[ -f "$SCRIPT_DIR/prebuilt/libai_buffer_ffi.so" && -f "$SCRIPT_DIR/prebuilt/libclassicui.so" && -f "$SCRIPT_DIR/prebuilt/librime.so" ]]; then
        BUNDLE_DIR="$SCRIPT_DIR/prebuilt"
        MODE="bundle"
    else
        MODE="source"
    fi
fi

# 检查二进制包版本是否与当前系统一致；不一致则自动切换为源码编译
if [[ "$MODE" == "bundle" && -f "$BUNDLE_DIR/manifest.env" ]]; then
    # shellcheck disable=SC1090
    source "$BUNDLE_DIR/manifest.env"
    if [[ -n "${FCITX_VER:-}" && "${FCITX_VER}" != "$(fcitx5 --version 2>/dev/null | head -n 1 | tr -d '[:space:]')" ]]; then
        echo "[提示] 预编译包 Fcitx5 版本 ($FCITX_VER) 与本机不一致，自动切换为源码编译模式！"
        MODE="source"
    fi
fi

# ------------------------------------------------------------------------------
# 准备产物：二进制直装 OR 源码编译
# ------------------------------------------------------------------------------
WORK_DIR="$TARGET_HOME/dev/ai_buffer_build"
SRC_FFI_SO=""
SRC_CLASSIC_SO=""
SRC_RIME_SO=""
SRC_SETTINGS_PY=""
SRC_EXAMPLE_CFG=""

if [[ "$MODE" == "bundle" ]]; then
    echo "[模式] 快速二进制迁移（免编译）：$BUNDLE_DIR"
    SRC_FFI_SO="$BUNDLE_DIR/libai_buffer_ffi.so"
    SRC_CLASSIC_SO="$BUNDLE_DIR/libclassicui.so"
    SRC_RIME_SO="$BUNDLE_DIR/librime.so"
    SRC_SETTINGS_PY="$BUNDLE_DIR/ai-buffer-settings"
    [[ -f "$BUNDLE_DIR/ai_buffer_config.example.json" ]] && SRC_EXAMPLE_CFG="$BUNDLE_DIR/ai_buffer_config.example.json"
else
    echo "[模式] 全自动源码编译部署（适配本机 Fcitx5 $FCITX_VER / fcitx5-rime $RIME_ADDON_VER）"
    mkdir -p "$WORK_DIR"

    if [[ "$SKIP_DEPS" -eq 0 ]] && command -v apt-get >/dev/null 2>&1; then
        echo "[1/5] 安装 Debian/Ubuntu 编译依赖..."
        run_root env DEBIAN_FRONTEND=noninteractive apt-get update -qq
        run_root env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
            git cmake ninja-build build-essential pkg-config gettext extra-cmake-modules \
            libfcitx5core-dev libfcitx5config-dev libfcitx5utils-dev fcitx5-modules-dev \
            librime-dev libssl-dev libcairo2-dev libpango1.0-dev libgdk-pixbuf-2.0-dev \
            libglib2.0-dev libwayland-dev libwayland-bin wayland-protocols libyoga-dev \
            libxcb1-dev libxcb-ewmh-dev libxcb-icccm4-dev libxcb-xinerama0-dev \
            libxcb-randr0-dev libxcb-util-dev libxcb-keysyms1-dev libxcb-xfixes0-dev \
            libxcb-xkb-dev libxcb-imdkit-dev libxkbcommon-dev libxkbcommon-x11-dev \
            libxkbfile-dev libfmt-dev libjson-c-dev libexpat1-dev uuid-dev \
            libsystemd-dev nlohmann-json3-dev iso-codes xkb-data libegl-dev \
            python3-pyqt6 >/dev/null
    fi

    if ! command -v cargo >/dev/null 2>&1; then
        echo "[错误] 未检测到 cargo/rustc，请先安装 Rust 工具链 (https://rustup.rs) 或使用 --bundle 模式。" >&2
        exit 1
    fi

    echo "[2/5] 拉取/更新 AI 缓存校对源码仓库..."
    REPO_DIR="$WORK_DIR/rime-weasel"
    if [[ -d "$REPO_DIR/.git" ]]; then
        git -C "$REPO_DIR" fetch origin "$REPO_BRANCH" --depth 1
        git -C "$REPO_DIR" checkout -B "$REPO_BRANCH" "origin/$REPO_BRANCH"
    else
        git clone --depth 1 --branch "$REPO_BRANCH" "$REPO_URL" "$REPO_DIR"
    fi

    echo "[3/5] 编译跨平台 Rust 核心库 libai_buffer_ffi.so..."
    RS_DIR="$WORK_DIR/ai_buffer_rs_linux"
    rm -rf "$RS_DIR"
    mkdir -p "$RS_DIR/crates"
    cp -a "$REPO_DIR/ai_buffer_rs/crates/ai-buffer-core" "$RS_DIR/crates/"
    cp -a "$REPO_DIR/ai_buffer_rs/crates/ai-buffer-ffi" "$RS_DIR/crates/"
    cat > "$RS_DIR/Cargo.toml" <<'EOF'
[workspace]
resolver = "2"
members = ["crates/ai-buffer-core", "crates/ai-buffer-ffi"]

[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
strip = true
EOF
    (cd "$RS_DIR" && cargo build --release -p ai-buffer-ffi)
    SRC_FFI_SO="$RS_DIR/target/release/libai_buffer_ffi.so"
    run_root install -m 755 "$SRC_FFI_SO" /usr/local/lib/libai_buffer_ffi.so
    run_root install -m 644 "$RS_DIR/crates/ai-buffer-ffi/include/ai_buffer_ffi.h" /usr/local/include/ai_buffer_ffi.h
    run_root ldconfig

    echo "[4/5] 编译补丁版 fcitx5 ($FCITX_VER) classicui..."
    F5_DIR="$WORK_DIR/fcitx5"
    rm -rf "$F5_DIR"
    git clone --depth 1 --branch "$FCITX_VER" https://github.com/fcitx/fcitx5.git "$F5_DIR"
    git -C "$F5_DIR" apply --3way "$REPO_DIR/ai_buffer_linux/fcitx5-classicui-ai-buffer.patch"
    cmake -B "$F5_DIR/build" -S "$F5_DIR" -G Ninja \
        -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr \
        -DUSE_SYSTEM_YOGA=ON -DENABLE_TEST=OFF -DENABLE_COVERAGE=OFF \
        -DENABLE_DOC=OFF -DENABLE_ENCHANT=OFF -DENABLE_XDGAUTOSTART=OFF \
        -DENABLE_EMOJI=OFF -DENABLE_DATA=OFF
    cmake --build "$F5_DIR/build" --target classicui -j"$(nproc)"
    SRC_CLASSIC_SO="$(find "$F5_DIR/build" -name 'libclassicui.so' | head -n 1)"

    echo "[5/5] 编译补丁版 fcitx5-rime ($RIME_ADDON_VER)..."
    FR_DIR="$WORK_DIR/fcitx5-rime"
    rm -rf "$FR_DIR"
    git clone --depth 1 --branch "$RIME_ADDON_VER" https://github.com/fcitx/fcitx5-rime.git "$FR_DIR"
    git -C "$FR_DIR" apply --3way "$REPO_DIR/ai_buffer_linux/fcitx5-rime-ai-buffer.patch"
    cmake -B "$FR_DIR/build" -S "$FR_DIR" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr
    cmake --build "$FR_DIR/build" -j"$(nproc)"
    SRC_RIME_SO="$(find "$FR_DIR/build" -name 'librime.so' | head -n 1)"

    SRC_SETTINGS_PY="$REPO_DIR/ai_buffer_linux/ai_buffer_settings.py"
    SRC_EXAMPLE_CFG="$REPO_DIR/ai_buffer/ai_buffer_config.example.json"
fi

# ------------------------------------------------------------------------------
# 安装产物（自动备份原版 .orig，保留已有用户配置）
# ------------------------------------------------------------------------------
echo "[安装] 部署共享库、插件与设置入口..."
run_root install -m 755 "$SRC_FFI_SO" /usr/local/lib/libai_buffer_ffi.so
run_root ldconfig

if [[ ! -f "$FCITX_PLUGIN_DIR/libclassicui.so.orig" ]]; then
    run_root cp -a "$FCITX_PLUGIN_DIR/libclassicui.so" "$FCITX_PLUGIN_DIR/libclassicui.so.orig"
fi
if [[ ! -f "$FCITX_PLUGIN_DIR/librime.so.orig" ]]; then
    run_root cp -a "$FCITX_PLUGIN_DIR/librime.so" "$FCITX_PLUGIN_DIR/librime.so.orig"
fi
run_root install -m 644 "$SRC_CLASSIC_SO" "$FCITX_PLUGIN_DIR/libclassicui.so"
run_root install -m 644 "$SRC_RIME_SO" "$FCITX_PLUGIN_DIR/librime.so"

if [[ -f "$SRC_SETTINGS_PY" ]]; then
    run_root install -m 755 "$SRC_SETTINGS_PY" /usr/local/bin/ai-buffer-settings
fi

# 安装桌面与应用菜单快捷方式
mkdir -p "$TARGET_HOME/.local/share/applications" "$LUA_DIR"
DESKTOP_CONTENT='[Desktop Entry]
Type=Application
Name=Rime AI 缓存校对设置
Comment=配置 Fcitx5 Rime AI 错别字校对与润色模型
Exec=/usr/local/bin/ai-buffer-settings
Icon=configure
Terminal=false
Categories=Settings;Utility;
'
printf '%s' "$DESKTOP_CONTENT" > "$TARGET_HOME/.local/share/applications/ai-buffer-settings.desktop"
if [[ -d "$TARGET_HOME/Desktop" ]]; then
    printf '%s' "$DESKTOP_CONTENT" > "$TARGET_HOME/Desktop/Rime AI 缓存校对设置.desktop"
    chmod +x "$TARGET_HOME/Desktop/Rime AI 缓存校对设置.desktop"
fi

# 保留已有 ai_buffer_config.json；若不存在则写入脱敏模板
if [[ -f "$LUA_DIR/ai_buffer_config.json" ]]; then
    echo "[OK] 检测到已有 ai_buffer_config.json，已完整保留你的模型与 API Key"
elif [[ -n "$SRC_EXAMPLE_CFG" && -f "$SRC_EXAMPLE_CFG" ]]; then
    cp "$SRC_EXAMPLE_CFG" "$LUA_DIR/ai_buffer_config.json"
    chmod 600 "$LUA_DIR/ai_buffer_config.json"
    echo "[提示] 首次部署：已创建默认 ai_buffer_config.json，请点击设置图标填入 API Key"
fi

# 自动为 Rime 方案补丁挂载 ai_buffer 开关（若尚未挂载）
python3 - "$RIME_DIR" <<'PYEOF'
import os, sys

rime_dir = sys.argv[1]
wp = os.path.join(rime_dir, "wanxiang_pro.custom.yaml")
if os.path.exists(wp):
    ws = open(wp, "r", encoding="utf-8").read()
    if "name: ai_buffer" not in ws:
        replaced = False
        for nl in ("\r\n", "\n"):
            if "toggle: tts_read" in ws:
                ws = ws.replace(
                    f'# --- 语音朗读开关快捷键：Ctrl+Shift+M ---{nl}    - {{ when: always, accept: "Control+Shift+M", toggle: tts_read }}{nl}    - {{ when: always, accept: "Control+Shift+m", toggle: tts_read }}',
                    '# --- AI 缓存校对开关快捷键：Ctrl+Shift+A ---\n    - { when: always, accept: "Control+Shift+A", toggle: ai_buffer }\n    - { when: always, accept: "Control+Shift+a", toggle: ai_buffer }'
                )
                ws = ws.replace(
                    f'# 语音朗读模块（选中候选词与上屏词朗读）{nl}  switches/+:{nl}    - name: tts_read{nl}      states: [ 朗读关, 朗读开 ]{nl}      reset: 1{nl}  engine/processors/+:{nl}    - lua_processor@*tts_reader',
                    '# AI 中间缓存校对模块（fcitx5-rime 原生 Rust FFI 引擎）\n  switches/+:\n    - name: ai_buffer\n      states: [ 校对关, 校对开 ]\n      reset: 1'
                )
                replaced = True
        if not replaced and "name: ai_buffer" not in ws:
            ws += (
                '\n  key_binder/bindings/+:\n'
                '    - { when: always, accept: "Control+Shift+A", toggle: ai_buffer }\n'
                '    - { when: always, accept: "Control+Shift+a", toggle: ai_buffer }\n'
                '  switches/+:\n'
                '    - name: ai_buffer\n'
                '      states: [ 校对关, 校对开 ]\n'
                '      reset: 1\n'
            )
        open(wp, "w", encoding="utf-8").write(ws)
        print("[OK] 已更新 wanxiang_pro.custom.yaml 挂载 ai_buffer 开关")
    else:
        print("[OK] wanxiang_pro.custom.yaml 已包含 ai_buffer 配置")

dp = os.path.join(rime_dir, "default.custom.yaml")
if os.path.exists(dp):
    ds = open(dp, "r", encoding="utf-8").read()
    if "- ai_buffer" not in ds:
        if "- tts_read" in ds:
            ds = ds.replace("- tts_read", "- ai_buffer")
        elif "switcher/save_options/+:" in ds:
            ds = ds.replace("switcher/save_options/+:", "switcher/save_options/+:\n    - ai_buffer", 1)
        open(dp, "w", encoding="utf-8").write(ds)
        print("[OK] 已更新 default.custom.yaml 持久化 ai_buffer 状态")
PYEOF

chown -R "$TARGET_USER:$TARGET_USER" \
    "$TARGET_HOME/.local/share/applications/ai-buffer-settings.desktop" \
    "$LUA_DIR" \
    "$RIME_DIR/wanxiang_pro.custom.yaml" \
    "$RIME_DIR/default.custom.yaml" 2>/dev/null || true
if [[ -f "$TARGET_HOME/Desktop/Rime AI 缓存校对设置.desktop" ]]; then
    chown "$TARGET_USER:$TARGET_USER" "$TARGET_HOME/Desktop/Rime AI 缓存校对设置.desktop" 2>/dev/null || true
fi

if [[ "$HOLD_APT" -eq 1 ]] && command -v apt-mark >/dev/null 2>&1; then
    run_root apt-mark hold fcitx5 fcitx5-modules fcitx5-rime >/dev/null 2>&1 || true
    echo "[OK] 已锁定 apt fcitx5 包版本，防止系统更新覆盖补丁"
fi

restart_fcitx5

echo ""
echo "============================================================"
echo " 部署完成！"
echo "  · 按 Ctrl+Shift+A 开启/关闭 AI 缓存校对（默认已开启）"
echo "  · 点击弹窗右上角「⚙」或桌面图标打开独立设置"
echo "  · 如需恢复原版：bash $0 --rollback"
echo "============================================================"
