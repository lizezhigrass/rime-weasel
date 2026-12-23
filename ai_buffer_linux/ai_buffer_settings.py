#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
Rime Fcitx5 · AI 缓存校对独立设置窗口 (KDE Plasma 6 / PyQt6 原生版)
与 Windows 版共享完全一致的 ai_buffer_config.json 格式，并通过 libai_buffer_ffi.so 在线测试连接。
"""

import ctypes
import json
import os
import subprocess
import sys
import threading

from PyQt6.QtCore import Qt, pyqtSignal, QObject
from PyQt6.QtWidgets import (
    QApplication,
    QCheckBox,
    QComboBox,
    QFormLayout,
    QGroupBox,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QMainWindow,
    QMessageBox,
    QPushButton,
    QRadioButton,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

LUA_DIR = os.environ.get(
    "AI_BUFFER_LUA_DIR",
    os.path.join(os.path.expanduser("~"), ".local", "share", "fcitx5", "rime", "lua"),
)
CONFIG_PATH = os.path.join(LUA_DIR, "ai_buffer_config.json")

REASONING_OPTIONS = [
    ("default", "默认（不传参数）"),
    ("none", "none（关闭思考，最快）"),
    ("minimal", "minimal（极简思考）"),
    ("low", "low（低深度）"),
    ("medium", "medium（中深度）"),
    ("high", "high（高深度）"),
]

PRESETS = [
    ("DeepSeek", "https://api.deepseek.com/v1", "deepseek-chat"),
    ("Gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "gemini-2.0-flash"),
    ("OpenAI", "https://api.openai.com/v1", "gpt-4o-mini"),
    ("硅基流动", "https://api.siliconflow.cn/v1", "Qwen/Qwen2.5-7B-Instruct"),
    ("本地 Ollama", "http://127.0.0.1:11434/v1", "qwen2.5:7b"),
]

DEFAULT_CFG = {
    "enabled": True,
    "theme": "dark",
    "min_chars_for_ai": 3,
    "auto_check_on_sentence_end": True,
    "sentence_end_chars": "。！？，；!?,;",
    "mock_mode_when_no_key": True,
    "models": [
        {
            "id": "model_1",
            "name": "DeepSeek 默认",
            "api_base": "https://api.deepseek.com/v1",
            "api_key": "",
            "api_key_env": "AI_BUFFER_API_KEY",
            "model": "deepseek-chat",
            "timeout_sec": 15.0,
            "temperature": 0.1,
            "default_reasoning": "default",
        }
    ],
    "active_check_model_id": "model_1",
    "active_polish_model_id": "",
    "check_reasoning_effort": "default",
    "polish_reasoning_effort": "default",
}


def load_cfg() -> dict:
    cfg = json.loads(json.dumps(DEFAULT_CFG))
    if os.path.exists(CONFIG_PATH):
        try:
            with open(CONFIG_PATH, "r", encoding="utf-8") as f:
                raw = json.load(f)
            if isinstance(raw, dict):
                cfg.update(raw)
        except Exception:
            pass
    if not isinstance(cfg.get("models"), list) or not cfg["models"]:
        cfg["models"] = json.loads(json.dumps(DEFAULT_CFG["models"]))
    return cfg


def save_cfg(cfg: dict) -> None:
    os.makedirs(os.path.dirname(CONFIG_PATH), exist_ok=True)
    tmp = CONFIG_PATH + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(cfg, f, ensure_ascii=False, indent=2)
    os.replace(tmp, CONFIG_PATH)


def reasoning_label(code: str) -> str:
    for k, v in REASONING_OPTIONS:
        if k == code:
            return v
    return REASONING_OPTIONS[0][1]


def reasoning_code(label: str) -> str:
    for k, v in REASONING_OPTIONS:
        if v == label or k == label:
            return k
    return "default"


def test_via_ffi(task: str) -> str:
    lib_path = "/usr/local/lib/libai_buffer_ffi.so"
    if not os.path.exists(lib_path):
        return "未找到 /usr/local/lib/libai_buffer_ffi.so"
    lib = ctypes.CDLL(lib_path)
    lib.ai_buf_create.argtypes = [ctypes.c_char_p]
    lib.ai_buf_create.restype = ctypes.c_void_p
    lib.ai_buf_destroy.argtypes = [ctypes.c_void_p]
    lib.ai_buf_test_model.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    lib.ai_buf_test_model.restype = ctypes.c_void_p
    lib.ai_buf_free_str.argtypes = [ctypes.c_void_p]

    h = lib.ai_buf_create(LUA_DIR.encode("utf-8"))
    if not h:
        return "初始化 FFI 失败"
    try:
        ptr = lib.ai_buf_test_model(h, task.encode("utf-8"))
        if not ptr:
            return "测试返回为空"
        msg = ctypes.cast(ptr, ctypes.c_char_p).value.decode("utf-8", "replace")
        lib.ai_buf_free_str(ptr)
        return msg
    finally:
        lib.ai_buf_destroy(h)


class TestSignal(QObject):
    done = pyqtSignal(str, bool)


class SettingsWindow(QMainWindow):
    def __init__(self) -> None:
        super().__init__()
        self.setWindowTitle("Rime Fcitx5 · AI 缓存校对独立设置")
        self.resize(780, 560)
        self.cfg = load_cfg()
        self.models = json.loads(json.dumps(self.cfg["models"]))
        self.sel_idx = 0
        self.id_by_disp = {}
        self.sig = TestSignal()
        self.sig.done.connect(self._on_test_done)
        self._build_ui()
        self._refresh_lists()
        self._load_editor(0)

    def _model_disp(self, m: dict) -> str:
        name = (m.get("name") or "").strip() or (m.get("model") or "未命名")
        mid = (m.get("model") or "").strip()
        return f"{name} [{mid}]" if mid and mid != name else name

    def _build_ui(self) -> None:
        central = QWidget()
        self.setCentralWidget(central)
        root = QVBoxLayout(central)

        self.tabs = QTabWidget()
        root.addWidget(self.tabs)

        # --- Tab 1: General & Task Model Selection ---
        tab1 = QWidget()
        t1 = QVBoxLayout(tab1)

        gb_th = QGroupBox("外观主题偏好")
        th_l = QHBoxLayout(gb_th)
        self.rb_dark = QRadioButton("深色模式")
        self.rb_black = QRadioButton("纯黑模式 (OLED)")
        self.rb_light = QRadioButton("浅色模式")
        th = self.cfg.get("theme", "dark")
        self.rb_dark.setChecked(th == "dark")
        self.rb_black.setChecked(th == "black")
        self.rb_light.setChecked(th == "light")
        for rb in (self.rb_dark, self.rb_black, self.rb_light):
            th_l.addWidget(rb)
        th_l.addStretch()
        t1.addWidget(gb_th)

        gb_task = QGroupBox("选择任务所用模型与思考深度")
        tl = QVBoxLayout(gb_task)
        ef_labels = [v for _, v in REASONING_OPTIONS]

        r1 = QHBoxLayout()
        r1.addWidget(QLabel("查错模型："))
        self.cb_chk_model = QComboBox()
        self.cb_chk_model.setMinimumWidth(240)
        r1.addWidget(self.cb_chk_model, 1)
        r1.addWidget(QLabel("思考深度："))
        self.cb_chk_effort = QComboBox()
        self.cb_chk_effort.addItems(ef_labels)
        self.cb_chk_effort.setCurrentText(reasoning_label(self.cfg.get("check_reasoning_effort", "default")))
        r1.addWidget(self.cb_chk_effort)
        b_tchk = QPushButton("测试")
        b_tchk.clicked.connect(lambda: self._run_test("check"))
        r1.addWidget(b_tchk)
        tl.addLayout(r1)

        r2 = QHBoxLayout()
        r2.addWidget(QLabel("润色模型："))
        self.cb_pol_model = QComboBox()
        self.cb_pol_model.setMinimumWidth(240)
        r2.addWidget(self.cb_pol_model, 1)
        r2.addWidget(QLabel("思考深度："))
        self.cb_pol_effort = QComboBox()
        self.cb_pol_effort.addItems(ef_labels)
        self.cb_pol_effort.setCurrentText(reasoning_label(self.cfg.get("polish_reasoning_effort", "default")))
        r2.addWidget(self.cb_pol_effort)
        b_tpol = QPushButton("测试")
        b_tpol.clicked.connect(lambda: self._run_test("polish"))
        r2.addWidget(b_tpol)
        tl.addLayout(r2)
        t1.addWidget(gb_task)

        gb_beh = QGroupBox("触发与校对行为")
        bf = QFormLayout(gb_beh)
        self.ed_min_chars = QLineEdit(str(self.cfg.get("min_chars_for_ai", 3)))
        self.ed_min_chars.setMaximumWidth(80)
        bf.addRow("最小触发字数：", self.ed_min_chars)
        self.ed_puncts = QLineEdit(str(self.cfg.get("sentence_end_chars", "。！？，；!?,;")))
        bf.addRow("触发查错标点：", self.ed_puncts)
        chk_row = QHBoxLayout()
        self.chk_auto_sent = QCheckBox("句末标点后台自动查错（不打断输入）")
        self.chk_auto_sent.setChecked(bool(self.cfg.get("auto_check_on_sentence_end", True)))
        self.chk_mock = QCheckBox("无 API Key 时启用本地演示 Mock")
        self.chk_mock.setChecked(bool(self.cfg.get("mock_mode_when_no_key", True)))
        chk_row.addWidget(self.chk_auto_sent)
        chk_row.addWidget(self.chk_mock)
        chk_row.addStretch()
        bf.addRow(chk_row)
        t1.addWidget(gb_beh)

        hint = QLabel(
            "快捷键：Ctrl+Shift+A 开关 · 候选态完全继承 Rime 原有翻页/选词 · "
            "非候选态 Tab 切建议 / Space 采纳 / Enter 保留 / Esc 清空 · 全部处理完后 Space 或 Enter 原生上屏"
        )
        hint.setWordWrap(True)
        hint.setStyleSheet("color: gray; font-size: 11px;")
        t1.addWidget(hint)
        t1.addStretch()
        self.tabs.addTab(tab1, "常用与模型选择")

        # --- Tab 2: Model Library Manager ---
        tab2 = QWidget()
        t2 = QHBoxLayout(tab2)

        left = QVBoxLayout()
        left.addWidget(QLabel("已配置模型"))
        self.lb_models = QListWidget()
        self.lb_models.setMaximumWidth(230)
        self.lb_models.currentRowChanged.connect(self._on_row_changed)
        left.addWidget(self.lb_models)
        lbtns = QHBoxLayout()
        for lbl, fn in [("+ 新增", self._add_model), ("复制", self._dup_model), ("删除", self._del_model)]:
            b = QPushButton(lbl)
            b.clicked.connect(fn)
            lbtns.addWidget(b)
        left.addLayout(lbtns)
        t2.addLayout(left)

        right = QVBoxLayout()
        prow = QHBoxLayout()
        prow.addWidget(QLabel("快捷预设："))
        for plbl, pbase, pmod in PRESETS:
            b = QPushButton(plbl)
            b.clicked.connect(lambda _=False, l=plbl, ba=pbase, m=pmod: self._apply_preset(l, ba, m))
            prow.addWidget(b)
        prow.addStretch()
        right.addLayout(prow)

        form = QFormLayout()
        self.ed_m_name = QLineEdit()
        self.ed_m_base = QLineEdit()
        self.ed_m_model = QLineEdit()
        self.ed_m_key = QLineEdit()
        self.ed_m_key.setEchoMode(QLineEdit.EchoMode.Password)
        self.chk_show_key = QCheckBox("显示")
        self.chk_show_key.toggled.connect(
            lambda on: self.ed_m_key.setEchoMode(QLineEdit.EchoMode.Normal if on else QLineEdit.EchoMode.Password)
        )
        krow = QHBoxLayout()
        krow.addWidget(self.ed_m_key, 1)
        krow.addWidget(self.chk_show_key)
        self.ed_m_env = QLineEdit()
        self.cb_m_effort = QComboBox()
        self.cb_m_effort.addItems(ef_labels)
        self.ed_m_timeout = QLineEdit()
        self.ed_m_temp = QLineEdit()
        num_row = QHBoxLayout()
        num_row.addWidget(QLabel("超时(秒)："))
        num_row.addWidget(self.ed_m_timeout)
        num_row.addWidget(QLabel("温度(0~1)："))
        num_row.addWidget(self.ed_m_temp)

        form.addRow("显示名称：", self.ed_m_name)
        form.addRow("Base URL：", self.ed_m_base)
        form.addRow("Model 名称：", self.ed_m_model)
        form.addRow("API Key：", krow)
        form.addRow("环境变量名：", self.ed_m_env)
        form.addRow("默认思考深度：", self.cb_m_effort)
        form.addRow("参数：", num_row)
        right.addLayout(form)

        mact = QHBoxLayout()
        mact.addStretch()
        b_apply = QPushButton("应用到当前模型")
        b_apply.clicked.connect(self._apply_editor)
        mact.addWidget(b_apply)
        right.addLayout(mact)
        right.addStretch()
        t2.addLayout(right, 1)
        self.tabs.addTab(tab2, "模型库管理（单独设置）")

        # --- Footer ---
        self.lbl_status = QLabel("就绪（保存后 Fcitx5 会在下一次按键时自动热加载，无需重启输入法）")
        root.addWidget(self.lbl_status)

        foot = QHBoxLayout()
        b_json = QPushButton("打开 JSON")
        b_json.clicked.connect(self._open_json)
        foot.addWidget(b_json)
        foot.addStretch()
        b_cancel = QPushButton("取消")
        b_cancel.clicked.connect(self.close)
        b_save = QPushButton("保存生效")
        b_save.setDefault(True)
        b_save.clicked.connect(self._save)
        foot.addWidget(b_cancel)
        foot.addWidget(b_save)
        root.addLayout(foot)

    def _refresh_lists(self) -> None:
        self.lb_models.blockSignals(True)
        self.lb_models.clear()
        self.id_by_disp.clear()
        disps = []
        for m in self.models:
            d = self._model_disp(m)
            if d in self.id_by_disp:
                d = f"{d} ({m['id']})"
            self.id_by_disp[d] = m["id"]
            self.lb_models.addItem(d)
            disps.append(d)
        self.sel_idx = max(0, min(self.sel_idx, len(self.models) - 1))
        self.lb_models.setCurrentRow(self.sel_idx)
        self.lb_models.blockSignals(False)

        disp_by_id = {v: k for k, v in self.id_by_disp.items()}
        self.cb_chk_model.clear()
        self.cb_chk_model.addItems(disps)
        cid = self.cfg.get("active_check_model_id", "")
        if cid in disp_by_id:
            self.cb_chk_model.setCurrentText(disp_by_id[cid])

        self.cb_pol_model.clear()
        self.cb_pol_model.addItems(["（跟随查错模型）"] + disps)
        pid = self.cfg.get("active_polish_model_id", "")
        self.cb_pol_model.setCurrentText(disp_by_id.get(pid, "（跟随查错模型）"))

    def _load_editor(self, idx: int) -> None:
        if not (0 <= idx < len(self.models)):
            return
        m = self.models[idx]
        self.ed_m_name.setText(str(m.get("name", "")))
        self.ed_m_base.setText(str(m.get("api_base", "")))
        self.ed_m_model.setText(str(m.get("model", "")))
        self.ed_m_key.setText(str(m.get("api_key", "")))
        self.ed_m_env.setText(str(m.get("api_key_env", "")))
        self.cb_m_effort.setCurrentText(reasoning_label(str(m.get("default_reasoning", "default"))))
        self.ed_m_timeout.setText(str(m.get("timeout_sec", 15.0)))
        self.ed_m_temp.setText(str(m.get("temperature", 0.1)))

    def _save_editor_silent(self) -> None:
        if not (0 <= self.sel_idx < len(self.models)):
            return
        m = self.models[self.sel_idx]
        try:
            t_sec = max(2.0, float(self.ed_m_timeout.text().strip() or 15.0))
        except Exception:
            t_sec = 15.0
        try:
            temp = max(0.0, min(2.0, float(self.ed_m_temp.text().strip() or 0.1)))
        except Exception:
            temp = 0.1
        model_s = self.ed_m_model.text().strip()
        name_s = self.ed_m_name.text().strip() or model_s or "未命名"
        m.update(
            {
                "name": name_s,
                "api_base": self.ed_m_base.text().strip(),
                "model": model_s,
                "api_key": self.ed_m_key.text().strip(),
                "api_key_env": self.ed_m_env.text().strip(),
                "default_reasoning": reasoning_code(self.cb_m_effort.currentText()),
                "timeout_sec": t_sec,
                "temperature": temp,
            }
        )

    def _on_row_changed(self, row: int) -> None:
        if row < 0 or row >= len(self.models):
            return
        self._save_editor_silent()
        self.sel_idx = row
        self._load_editor(row)

    def _apply_preset(self, label: str, base: str, model: str) -> None:
        self.ed_m_name.setText(label)
        self.ed_m_base.setText(base)
        self.ed_m_model.setText(model)

    def _make_id(self) -> str:
        used = {m.get("id", "") for m in self.models}
        n = 1
        while f"model_{n}" in used:
            n += 1
        return f"model_{n}"

    def _add_model(self) -> None:
        self._save_editor_silent()
        self.models.append(
            {
                "id": self._make_id(),
                "name": "新模型",
                "api_base": "https://api.deepseek.com/v1",
                "api_key": "",
                "api_key_env": "AI_BUFFER_API_KEY",
                "model": "deepseek-chat",
                "timeout_sec": 15.0,
                "temperature": 0.1,
                "default_reasoning": "default",
            }
        )
        self.sel_idx = len(self.models) - 1
        self._refresh_lists()
        self._load_editor(self.sel_idx)

    def _dup_model(self) -> None:
        self._save_editor_silent()
        cp = json.loads(json.dumps(self.models[self.sel_idx]))
        cp["id"] = self._make_id()
        cp["name"] = f"{cp.get('name', '模型')} (副本)"
        self.models.append(cp)
        self.sel_idx = len(self.models) - 1
        self._refresh_lists()
        self._load_editor(self.sel_idx)

    def _del_model(self) -> None:
        if len(self.models) <= 1:
            QMessageBox.information(self, "提示", "至少需保留 1 个模型配置。")
            return
        self.models.pop(self.sel_idx)
        self.sel_idx = max(0, min(self.sel_idx, len(self.models) - 1))
        self._refresh_lists()
        self._load_editor(self.sel_idx)

    def _apply_editor(self) -> None:
        self._save_editor_silent()
        self._refresh_lists()
        self.lbl_status.setText("已更新当前模型参数（点击「保存生效」写入配置）。")

    def _build_cfg(self) -> dict:
        self._save_editor_silent()
        c = json.loads(json.dumps(self.cfg))
        c["theme"] = "black" if self.rb_black.isChecked() else ("light" if self.rb_light.isChecked() else "dark")
        c["models"] = json.loads(json.dumps(self.models))
        c["active_check_model_id"] = self.id_by_disp.get(self.cb_chk_model.currentText(), self.models[0]["id"])
        pt = self.cb_pol_model.currentText()
        c["active_polish_model_id"] = "" if pt == "（跟随查错模型）" else self.id_by_disp.get(pt, "")
        c["check_reasoning_effort"] = reasoning_code(self.cb_chk_effort.currentText())
        c["polish_reasoning_effort"] = reasoning_code(self.cb_pol_effort.currentText())
        try:
            c["min_chars_for_ai"] = max(1, int(self.ed_min_chars.text().strip() or 3))
        except Exception:
            c["min_chars_for_ai"] = 3
        c["sentence_end_chars"] = self.ed_puncts.text().strip() or "。！？，；!?,;"
        c["auto_check_on_sentence_end"] = self.chk_auto_sent.isChecked()
        c["mock_mode_when_no_key"] = self.chk_mock.isChecked()
        return c

    def _run_test(self, task: str) -> None:
        save_cfg(self._build_cfg())
        self.lbl_status.setText("正在通过 Rust FFI 引擎测试连接…")

        def worker():
            try:
                msg = test_via_ffi(task)
                self.sig.done.emit(msg, msg.startswith("成功"))
            except Exception as e:
                self.sig.done.emit(f"失败：{e}", False)

        threading.Thread(target=worker, daemon=True).start()

    def _on_test_done(self, msg: str, ok: bool) -> None:
        self.lbl_status.setStyleSheet("color: #22C55E;" if ok else "color: #EF4444;")
        self.lbl_status.setText(msg)

    def _open_json(self) -> None:
        if not os.path.exists(CONFIG_PATH):
            save_cfg(self._build_cfg())
        subprocess.Popen(["xdg-open", CONFIG_PATH])

    def _save(self) -> None:
        save_cfg(self._build_cfg())
        self.close()


def main() -> None:
    app = QApplication(sys.argv)
    w = SettingsWindow()
    w.show()
    sys.exit(app.exec())


if __name__ == "__main__":
    main()
