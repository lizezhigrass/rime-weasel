# -*- coding: utf-8 -*-
"""
Rime AI Buffer & Proofread Daemon (Windows, Python 3.11 stdlib only)
- Watches lua/ai_buffer_queue.jsonl written by lua/ai_buffer.lua (<0.1ms non-blocking IPC)
- Maintains buffered input text and updates lua/ai_buffer_state.txt (excluded app + buf flag)
- Calls configurable OpenAI-compatible AI API (or local Ollama / built-in mock when no key)
- Displays a sleek floating draft bar (non-activating) and step-by-step typo review card
- Commits confirmed text back to the original target window via clipboard+Ctrl+V or SendInput Unicode
"""

from __future__ import annotations

import ctypes
from ctypes import wintypes
import difflib
import http.client
import json
import os
import queue
import re
import ssl
import sys
import threading
import time
import tkinter as tk
from tkinter import messagebox, ttk
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Dict, List, Optional, Tuple

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
CONFIG_PATH = os.path.join(SCRIPT_DIR, "ai_buffer_config.json")
QUEUE_PATH = os.path.join(SCRIPT_DIR, "ai_buffer_queue.jsonl")
STATE_PATH = os.path.join(SCRIPT_DIR, "ai_buffer_state.txt")
CARET_PATH = os.path.join(SCRIPT_DIR, "ai_buffer_caret.txt")
PID_PATH = os.path.join(SCRIPT_DIR, "ai_buffer_daemon.pid")
LOG_PATH = os.path.join(SCRIPT_DIR, "ai_buffer_daemon.log")

# ---------------------------------------------------------------------------
# Logging helper (quiet, bounded)
# ---------------------------------------------------------------------------
def log_msg(msg: str) -> None:
    try:
        ts = time.strftime("%Y-%m-%d %H:%M:%S")
        line = f"[{ts}] {msg}\n"
        # Truncate if oversized
        if os.path.exists(LOG_PATH) and os.path.getsize(LOG_PATH) > 256 * 1024:
            with open(LOG_PATH, "w", encoding="utf-8") as f:
                f.write(line)
        else:
            with open(LOG_PATH, "a", encoding="utf-8") as f:
                f.write(line)
    except Exception:
        pass


# ---------------------------------------------------------------------------
# Win32 Helpers (DPI awareness, window focus, excluded process, SendInput)
# ---------------------------------------------------------------------------
user32 = ctypes.windll.user32
kernel32 = ctypes.windll.kernel32
advapi32 = ctypes.windll.advapi32

try:
    ctypes.windll.shcore.SetProcessDpiAwareness(1)
except Exception:
    try:
        user32.SetProcessDPIAware()
    except Exception:
        pass

GWL_EXSTYLE = -20
WS_EX_NOACTIVATE = 0x08000000
WS_EX_TOOLWINDOW = 0x00000080
WS_EX_TOPMOST = 0x00000008
SW_RESTORE = 9

PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
TOKEN_QUERY = 0x0008
TokenElevation = 20

INPUT_KEYBOARD = 1
KEYEVENTF_KEYUP = 0x0002
KEYEVENTF_UNICODE = 0x0004
VK_CONTROL = 0x11
VK_V = 0x56
VK_PRIOR = 0x21
VK_NEXT = 0x22

CF_UNICODETEXT = 13
GMEM_MOVEABLE = 0x0002

ULONG_PTR = ctypes.c_uint64 if ctypes.sizeof(ctypes.c_void_p) == 8 else ctypes.c_uint32


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [
        ("wVk", wintypes.WORD),
        ("wScan", wintypes.WORD),
        ("dwFlags", wintypes.DWORD),
        ("time", wintypes.DWORD),
        ("dwExtraInfo", ULONG_PTR),
    ]


class _INPUT_UNION(ctypes.Union):
    _fields_ = [("ki", KEYBDINPUT), ("pad", ctypes.c_byte * 32)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wintypes.DWORD), ("union", _INPUT_UNION)]


class RECT(ctypes.Structure):
    _fields_ = [
        ("left", wintypes.LONG),
        ("top", wintypes.LONG),
        ("right", wintypes.LONG),
        ("bottom", wintypes.LONG),
    ]


class POINT(ctypes.Structure):
    _fields_ = [("x", wintypes.LONG), ("y", wintypes.LONG)]


class GUITHREADINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("flags", wintypes.DWORD),
        ("hwndActive", wintypes.HWND),
        ("hwndFocus", wintypes.HWND),
        ("hwndCapture", wintypes.HWND),
        ("hwndMenuOwner", wintypes.HWND),
        ("hwndMoveSize", wintypes.HWND),
        ("hwndCaret", wintypes.HWND),
        ("rcCaret", RECT),
    ]


class MONITORINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("rcMonitor", RECT),
        ("rcWork", RECT),
        ("dwFlags", wintypes.DWORD),
    ]


WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)


def _set_win_types() -> None:
    user32.GetForegroundWindow.restype = wintypes.HWND
    user32.SetForegroundWindow.argtypes = [wintypes.HWND]
    user32.SetForegroundWindow.restype = wintypes.BOOL
    user32.SetFocus.argtypes = [wintypes.HWND]
    user32.SetFocus.restype = wintypes.HWND
    user32.IsWindow.argtypes = [wintypes.HWND]
    user32.IsWindow.restype = wintypes.BOOL
    user32.IsWindowVisible.argtypes = [wintypes.HWND]
    user32.IsWindowVisible.restype = wintypes.BOOL
    user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
    user32.FindWindowW.restype = wintypes.HWND
    user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(RECT)]
    user32.GetWindowRect.restype = wintypes.BOOL
    user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
    user32.GetClassNameW.restype = ctypes.c_int
    user32.GetWindowTextLengthW.argtypes = [wintypes.HWND]
    user32.GetWindowTextLengthW.restype = ctypes.c_int
    user32.GetGUIThreadInfo.argtypes = [wintypes.DWORD, ctypes.POINTER(GUITHREADINFO)]
    user32.GetGUIThreadInfo.restype = wintypes.BOOL
    user32.ClientToScreen.argtypes = [wintypes.HWND, ctypes.POINTER(POINT)]
    user32.ClientToScreen.restype = wintypes.BOOL
    user32.MonitorFromPoint.argtypes = [POINT, wintypes.DWORD]
    user32.MonitorFromPoint.restype = wintypes.HMONITOR
    user32.GetMonitorInfoW.argtypes = [wintypes.HMONITOR, ctypes.POINTER(MONITORINFO)]
    user32.GetMonitorInfoW.restype = wintypes.BOOL
    user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user32.GetWindowThreadProcessId.restype = wintypes.DWORD
    user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
    user32.GetWindowLongW.restype = wintypes.LONG
    user32.SetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int, wintypes.LONG]
    user32.SetWindowLongW.restype = wintypes.LONG
    user32.SetWindowPos.argtypes = [
        wintypes.HWND,
        wintypes.HWND,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_int,
        ctypes.c_int,
        wintypes.UINT,
    ]
    user32.SetWindowPos.restype = wintypes.BOOL
    user32.SendInput.argtypes = [wintypes.UINT, ctypes.POINTER(INPUT), ctypes.c_int]
    user32.SendInput.restype = wintypes.UINT
    user32.OpenClipboard.argtypes = [wintypes.HWND]
    user32.OpenClipboard.restype = wintypes.BOOL
    user32.CloseClipboard.restype = wintypes.BOOL
    user32.EmptyClipboard.restype = wintypes.BOOL
    user32.GetClipboardData.argtypes = [wintypes.UINT]
    user32.GetClipboardData.restype = wintypes.HANDLE
    user32.SetClipboardData.argtypes = [wintypes.UINT, wintypes.HANDLE]
    user32.SetClipboardData.restype = wintypes.HANDLE
    user32.AttachThreadInput.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]
    user32.AttachThreadInput.restype = wintypes.BOOL

    kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel32.OpenProcess.restype = wintypes.HANDLE
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel32.CloseHandle.restype = wintypes.BOOL
    kernel32.QueryFullProcessImageNameW.argtypes = [
        wintypes.HANDLE,
        wintypes.DWORD,
        wintypes.LPWSTR,
        ctypes.POINTER(wintypes.DWORD),
    ]
    kernel32.QueryFullProcessImageNameW.restype = wintypes.BOOL
    kernel32.GlobalAlloc.argtypes = [wintypes.UINT, ctypes.c_size_t]
    kernel32.GlobalAlloc.restype = wintypes.HGLOBAL
    kernel32.GlobalLock.argtypes = [wintypes.HGLOBAL]
    kernel32.GlobalLock.restype = wintypes.LPVOID
    kernel32.GlobalUnlock.argtypes = [wintypes.HGLOBAL]
    kernel32.GlobalUnlock.restype = wintypes.BOOL
    kernel32.GlobalFree.argtypes = [wintypes.HGLOBAL]
    kernel32.GlobalFree.restype = wintypes.HGLOBAL
    kernel32.GetCurrentThreadId.restype = wintypes.DWORD


_set_win_types()


def get_hwnd_process_info(hwnd: int) -> Tuple[int, str]:
    if not hwnd:
        return 0, ""
    pid = wintypes.DWORD(0)
    user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
    if not pid.value:
        return 0, ""
    proc = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid.value)
    if not proc:
        return pid.value, ""
    try:
        buf = ctypes.create_unicode_buffer(512)
        size = wintypes.DWORD(512)
        if kernel32.QueryFullProcessImageNameW(proc, 0, buf, ctypes.byref(size)):
            return pid.value, os.path.basename(buf.value)
        return pid.value, ""
    finally:
        kernel32.CloseHandle(proc)


def is_process_elevated(pid: int) -> bool:
    if not pid:
        return False
    proc = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not proc:
        # Often access denied means elevated/system process when we run unelevated
        return True
    try:
        token = wintypes.HANDLE()
        if not advapi32.OpenProcessToken(proc, TOKEN_QUERY, ctypes.byref(token)):
            return False
        try:
            elev = wintypes.DWORD(0)
            ret_len = wintypes.DWORD(0)
            ok = advapi32.GetTokenInformation(
                token, TokenElevation, ctypes.byref(elev), ctypes.sizeof(elev), ctypes.byref(ret_len)
            )
            return bool(ok and elev.value)
        finally:
            kernel32.CloseHandle(token)
    finally:
        kernel32.CloseHandle(proc)


def get_clipboard_text() -> Optional[str]:
    for _ in range(5):
        if user32.OpenClipboard(None):
            try:
                handle = user32.GetClipboardData(CF_UNICODETEXT)
                if not handle:
                    return None
                ptr = kernel32.GlobalLock(handle)
                if not ptr:
                    return None
                try:
                    return ctypes.wstring_at(ptr)
                finally:
                    kernel32.GlobalUnlock(handle)
            finally:
                user32.CloseClipboard()
        time.sleep(0.015)
    return None


def set_clipboard_text(text: str) -> bool:
    data = (text + "\0").encode("utf-16-le")
    for _ in range(5):
        if user32.OpenClipboard(None):
            try:
                user32.EmptyClipboard()
                hmem = kernel32.GlobalAlloc(GMEM_MOVEABLE, len(data))
                if not hmem:
                    return False
                ptr = kernel32.GlobalLock(hmem)
                if not ptr:
                    kernel32.GlobalFree(hmem)
                    return False
                ctypes.memmove(ptr, data, len(data))
                kernel32.GlobalUnlock(hmem)
                if not user32.SetClipboardData(CF_UNICODETEXT, hmem):
                    kernel32.GlobalFree(hmem)
                    return False
                return True
            finally:
                user32.CloseClipboard()
        time.sleep(0.015)
    return False


_cached_weasel_panel_hwnd = 0


def _find_atl_panel_for_pid(target_pid: int) -> int:
    if not target_pid:
        return 0
    found_vis = []
    found_any = []

    def _enum_cb(hwnd, _lp):
        p = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(p))
        if p.value == target_pid:
            cls = ctypes.create_unicode_buffer(64)
            user32.GetClassNameW(hwnd, cls, 64)
            if cls.value.startswith("ATL:") and user32.GetWindowTextLengthW(hwnd) == 0:
                ex = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
                if ex & WS_EX_TOOLWINDOW:
                    if user32.IsWindowVisible(hwnd):
                        found_vis.append(int(hwnd))
                    else:
                        found_any.append(int(hwnd))
        return True

    user32.EnumWindows(WNDENUMPROC(_enum_cb), 0)
    if found_vis:
        return found_vis[0]
    if found_any:
        return found_any[0]
    return 0


def find_weasel_panel_hwnd(target_hwnd: int = 0) -> int:
    """Finds the active WeaselPanel (in TSF foreground process first, then WeaselServer)."""
    # 1. TSF apps (Chrome, VSCode, WeChat, Word, Win11 Notepad) host WeaselPanel in target_pid!
    fg = target_hwnd or user32.GetForegroundWindow()
    if fg:
        fg_pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(fg, ctypes.byref(fg_pid))
        if fg_pid.value:
            tsf_panel = _find_atl_panel_for_pid(fg_pid.value)
            if tsf_panel:
                return tsf_panel

    # 2. Legacy IMM32 apps host WeaselPanel inside WeaselServer.exe
    global _cached_weasel_panel_hwnd
    if _cached_weasel_panel_hwnd and user32.IsWindow(_cached_weasel_panel_hwnd):
        return _cached_weasel_panel_hwnd
    ipc = user32.FindWindowW("WeaselIPCWindow_1.0", None)
    if not ipc:
        return 0
    weasel_pid = wintypes.DWORD(0)
    user32.GetWindowThreadProcessId(ipc, ctypes.byref(weasel_pid))
    if not weasel_pid.value:
        return 0
    srv_panel = _find_atl_panel_for_pid(weasel_pid.value)
    if srv_panel:
        _cached_weasel_panel_hwnd = srv_panel
        return srv_panel
    return 0


def _read_weasel_server_caret(min_mtime: float = 0.0) -> Optional[Tuple[int, int, int, int]]:
    """Reads exact TSF/IMM32 caret rect written by patched WeaselServer.exe."""
    try:
        if not os.path.exists(CARET_PATH):
            return None
        mt = os.path.getmtime(CARET_PATH)
        if time.time() - mt > 60.0:
            return None
        if min_mtime > 0.0 and mt < min_mtime:
            return None
        with open(CARET_PATH, "r", encoding="utf-8") as f:
            line = f.readline().strip()
        parts = [int(x) for x in line.split(",")]
        if len(parts) == 4 and (parts[2] > parts[0] or parts[3] > parts[1]):
            return (parts[0], parts[1], parts[2], parts[3])
    except Exception:
        pass
    return None


def get_caret_anchor_rect(target_hwnd: int = 0, min_caret_mtime: float = 0.0) -> Optional[Tuple[int, int, int, int, bool]]:
    """Returns (left, top, right, bottom, is_native_panel_visible) in screen coords."""
    # Tier 1: Patched WeaselServer.exe direct UpdateInputPosition export (native panel hidden)
    srv_rc = _read_weasel_server_caret(min_mtime=min_caret_mtime)
    if srv_rc is not None:
        return (srv_rc[0], srv_rc[1], srv_rc[2], srv_rc[3], False)

    # Tier 2: Live WeaselPanel in TSF foreground app PID (or WeaselServer PID)
    panel = find_weasel_panel_hwnd(target_hwnd)
    if panel:
        r = RECT()
        if user32.GetWindowRect(panel, ctypes.byref(r)):
            w, h = r.right - r.left, r.bottom - r.top
            if w > 0 and h > 0 and r.left > -10000 and r.top > -10000:
                vis = bool(user32.IsWindowVisible(panel))
                return (r.left, r.top, r.right, r.bottom, vis)

    # Tier 3: Classic Win32 GetGUIThreadInfo caret rect
    hwnd = target_hwnd or user32.GetForegroundWindow()
    if hwnd:
        tid = user32.GetWindowThreadProcessId(hwnd, None)
        if tid:
            gti = GUITHREADINFO()
            gti.cbSize = ctypes.sizeof(GUITHREADINFO)
            if user32.GetGUIThreadInfo(tid, ctypes.byref(gti)) and gti.hwndCaret:
                rc = gti.rcCaret
                if rc.right > rc.left or rc.bottom > rc.top:
                    pt1 = POINT(rc.left, rc.top)
                    pt2 = POINT(rc.right, rc.bottom)
                    user32.ClientToScreen(gti.hwndCaret, ctypes.byref(pt1))
                    user32.ClientToScreen(gti.hwndCaret, ctypes.byref(pt2))
                    return (pt1.x, pt1.y, pt2.x, pt2.y, False)
    return None


def get_focused_child_hwnd(top_hwnd: int) -> int:
    if not top_hwnd or not user32.IsWindow(top_hwnd):
        return 0
    tid = user32.GetWindowThreadProcessId(top_hwnd, None)
    if not tid:
        return 0
    gti = GUITHREADINFO()
    gti.cbSize = ctypes.sizeof(GUITHREADINFO)
    if user32.GetGUIThreadInfo(tid, ctypes.byref(gti)) and gti.hwndFocus:
        return int(gti.hwndFocus)
    return 0


def get_monitor_work_area(x: int, y: int) -> Tuple[int, int, int, int]:
    MONITOR_DEFAULTTONEAREST = 2
    hm = user32.MonitorFromPoint(POINT(x, y), MONITOR_DEFAULTTONEAREST)
    if hm:
        mi = MONITORINFO()
        mi.cbSize = ctypes.sizeof(MONITORINFO)
        if user32.GetMonitorInfoW(hm, ctypes.byref(mi)):
            r = mi.rcWork
            return (r.left, r.top, r.right, r.bottom)
    return (0, 0, user32.GetSystemMetrics(0), user32.GetSystemMetrics(1) - 48)


def focus_window(hwnd: int, focus_hwnd: int = 0) -> bool:
    if not hwnd or not user32.IsWindow(hwnd):
        return False
    cur_fg = user32.GetForegroundWindow()
    cur_tid = kernel32.GetCurrentThreadId()
    fg_tid = user32.GetWindowThreadProcessId(cur_fg, None) if cur_fg else 0
    target_tid = user32.GetWindowThreadProcessId(hwnd, None)
    try:
        if fg_tid and fg_tid != cur_tid:
            user32.AttachThreadInput(cur_tid, fg_tid, True)
        if target_tid and target_tid != cur_tid:
            user32.AttachThreadInput(cur_tid, target_tid, True)
        if cur_fg != hwnd:
            user32.SetForegroundWindow(hwnd)
        if focus_hwnd and user32.IsWindow(focus_hwnd):
            user32.SetFocus(focus_hwnd)
    except Exception:
        pass
    finally:
        if fg_tid and fg_tid != cur_tid:
            user32.AttachThreadInput(cur_tid, fg_tid, False)
        if target_tid and target_tid != cur_tid:
            user32.AttachThreadInput(cur_tid, target_tid, False)
    return user32.GetForegroundWindow() == hwnd


def send_ctrl_v() -> None:
    arr = (INPUT * 4)()
    keys = [
        (VK_CONTROL, 0),
        (VK_V, 0),
        (VK_V, KEYEVENTF_KEYUP),
        (VK_CONTROL, KEYEVENTF_KEYUP),
    ]
    for i, (vk, flags) in enumerate(keys):
        arr[i].type = INPUT_KEYBOARD
        arr[i].union.ki = KEYBDINPUT(wVk=vk, wScan=0, dwFlags=flags, time=0, dwExtraInfo=0)
    user32.SendInput(4, arr, ctypes.sizeof(INPUT))


def send_vk(vk: int) -> None:
    arr = (INPUT * 2)()
    arr[0].type = INPUT_KEYBOARD
    arr[0].union.ki = KEYBDINPUT(wVk=vk, wScan=0, dwFlags=0, time=0, dwExtraInfo=0)
    arr[1].type = INPUT_KEYBOARD
    arr[1].union.ki = KEYBDINPUT(wVk=vk, wScan=0, dwFlags=KEYEVENTF_KEYUP, time=0, dwExtraInfo=0)
    user32.SendInput(2, arr, ctypes.sizeof(INPUT))


def send_unicode_text(text: str) -> None:
    if not text:
        return
    # Encode UTF-16LE code units so surrogate pairs are handled correctly
    raw = text.encode("utf-16-le")
    units = [int.from_bytes(raw[i : i + 2], "little") for i in range(0, len(raw), 2)]
    chunk_size = 64
    for start in range(0, len(units), chunk_size):
        chunk = units[start : start + chunk_size]
        arr = (INPUT * (len(chunk) * 2))()
        idx = 0
        for u in chunk:
            arr[idx].type = INPUT_KEYBOARD
            arr[idx].union.ki = KEYBDINPUT(wVk=0, wScan=u, dwFlags=KEYEVENTF_UNICODE, time=0, dwExtraInfo=0)
            idx += 1
            arr[idx].type = INPUT_KEYBOARD
            arr[idx].union.ki = KEYBDINPUT(
                wVk=0, wScan=u, dwFlags=KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, time=0, dwExtraInfo=0
            )
            idx += 1
        user32.SendInput(len(chunk) * 2, arr, ctypes.sizeof(INPUT))
        if start + chunk_size < len(units):
            time.sleep(0.01)


def set_no_activate_style(widget: tk.Toplevel) -> None:
    try:
        widget.update_idletasks()
        hwnd = int(widget.wm_frame(), 16)
        style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        user32.SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST)
    except Exception:
        pass


def set_activatable_style(widget: tk.Toplevel) -> None:
    try:
        widget.update_idletasks()
        hwnd = int(widget.wm_frame(), 16)
        style = user32.GetWindowLongW(hwnd, GWL_EXSTYLE)
        new_style = (style & ~WS_EX_NOACTIVATE) | WS_EX_TOOLWINDOW | WS_EX_TOPMOST
        user32.SetWindowLongW(hwnd, GWL_EXSTYLE, new_style)
    except Exception:
        pass


def get_tk_hwnd(widget: tk.Misc) -> int:
    try:
        return int(widget.wm_frame(), 16)
    except Exception:
        return 0


def move_window_no_activate(win: tk.Toplevel, x: int, y: int) -> None:
    """Flicker-free Win32 SetWindowPos move that works reliably with WS_EX_NOACTIVATE."""
    HWND_TOPMOST = wintypes.HWND(-1)
    SWP_NOSIZE = 0x0001
    SWP_NOACTIVATE = 0x0010
    try:
        hwnd = get_tk_hwnd(win)
        if hwnd:
            user32.SetWindowPos(hwnd, HWND_TOPMOST, int(x), int(y), 0, 0, SWP_NOSIZE | SWP_NOACTIVATE)
            return
    except Exception:
        pass
    try:
        win.geometry(f"+{int(x)}+{int(y)}")
    except Exception:
        pass


# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------
THEMES: Dict[str, Dict[str, str]] = {
    "dark": {
        "label": "深色",
        "bg": "#1E2028",
        "bg_alt": "#1A1C23",
        "card_bg": "#262A36",
        "input_bg": "#2B2F3B",
        "border": "#3B4261",
        "border_review": "#7AA2F7",
        "border_edit": "#9ECE6A",
        "fg": "#E6E9F0",
        "fg_strong": "#FFFFFF",
        "muted": "#788296",
        "hint": "#6D7689",
        "accent": "#7AA2F7",
        "accent_fg": "#111318",
        "green": "#9ECE6A",
        "green_fg": "#111318",
        "yellow": "#E0AF68",
        "red": "#F7768E",
        "btn_bg": "#2E3444",
        "btn_fg": "#E6E9F0",
        "skip_bg": "#3B4261",
        "select_bg": "#3B4261",
        "select_fg": "#FFFFFF",
        "cur_issue_bg": "#5C2B32",
        "cur_issue_fg": "#FF9E64",
        "other_issue_bg": "#3C3524",
        "other_issue_fg": "#E0AF68",
        "accepted_bg": "#23382D",
        "accepted_fg": "#9ECE6A",
    },
    "black": {
        "label": "纯黑",
        "bg": "#000000",
        "bg_alt": "#050507",
        "card_bg": "#0F1014",
        "input_bg": "#14161C",
        "border": "#262936",
        "border_review": "#6B93FF",
        "border_edit": "#7CE38B",
        "fg": "#F0F2F5",
        "fg_strong": "#FFFFFF",
        "muted": "#8A92A6",
        "hint": "#6E768A",
        "accent": "#6B93FF",
        "accent_fg": "#000000",
        "green": "#7CE38B",
        "green_fg": "#000000",
        "yellow": "#F2CC60",
        "red": "#FF7B72",
        "btn_bg": "#1A1D24",
        "btn_fg": "#F0F2F5",
        "skip_bg": "#232834",
        "select_bg": "#2D3342",
        "select_fg": "#FFFFFF",
        "cur_issue_bg": "#491B21",
        "cur_issue_fg": "#FFA657",
        "other_issue_bg": "#332A14",
        "other_issue_fg": "#F2CC60",
        "accepted_bg": "#122B1B",
        "accepted_fg": "#7CE38B",
    },
    "light": {
        "label": "浅色",
        "bg": "#F5F6FA",
        "bg_alt": "#FFFFFF",
        "card_bg": "#ECEFF5",
        "input_bg": "#FFFFFF",
        "border": "#CFD6E4",
        "border_review": "#2B6CB0",
        "border_edit": "#2F855A",
        "fg": "#1F2937",
        "fg_strong": "#111827",
        "muted": "#6B7280",
        "hint": "#6B7280",
        "accent": "#2563EB",
        "accent_fg": "#FFFFFF",
        "green": "#16A34A",
        "green_fg": "#FFFFFF",
        "yellow": "#B45309",
        "red": "#DC2626",
        "btn_bg": "#E2E8F0",
        "btn_fg": "#1F2937",
        "skip_bg": "#CBD5E1",
        "select_bg": "#BFDBFE",
        "select_fg": "#111827",
        "cur_issue_bg": "#FEE2E2",
        "cur_issue_fg": "#B91C1C",
        "other_issue_bg": "#FEF3C7",
        "other_issue_fg": "#92400E",
        "accepted_bg": "#DCFCE7",
        "accepted_fg": "#166534",
    },
}

REASONING_OPTIONS: List[Tuple[str, str]] = [
    ("default", "默认（不传参数）"),
    ("none", "none（关闭思考，最快）"),
    ("minimal", "minimal（极简思考）"),
    ("low", "low（低深度）"),
    ("medium", "medium（中深度）"),
    ("high", "high（高深度）"),
]


def get_theme(cfg: Dict[str, Any]) -> Dict[str, str]:
    key = str(cfg.get("theme", "dark")).lower()
    return THEMES.get(key, THEMES["dark"])


def reasoning_label(code: str) -> str:
    for k, v in REASONING_OPTIONS:
        if k == code:
            return v
    return code or "默认（不传参数）"


def reasoning_code_from_label(label: str) -> str:
    for k, v in REASONING_OPTIONS:
        if v == label or k == label:
            return k
    return "default"


def _make_profile_id(models: List[Dict[str, Any]]) -> str:
    existing = {str(m.get("id", "")) for m in models}
    n = 1
    while f"model_{n}" in existing:
        n += 1
    return f"model_{n}"


DEFAULT_CONFIG: Dict[str, Any] = {
    "enabled": True,
    "mode": "check",
    "theme": "dark",  # "dark" (深色) | "black" (纯黑) | "light" (浅色)
    "follow_caret": True,
    "buffered_enter_action": "commit",  # "commit" (回车直出，配合空格查错) | "check" (先查错无误上屏)
    "min_chars_for_ai": 3,
    "auto_check_on_sentence_end": True,
    "sentence_end_chars": "。！？，；!?,;",
    "auto_commit_when_no_issues": True,
    "no_issue_toast_ms": 650,
    "auto_paste_delay_ms": 65,
    "restore_clipboard": True,
    "clipboard_restore_delay_ms": 300,
    "commit_method": "clipboard",
    "mock_mode_when_no_key": True,
    "models": [
        {
            "id": "model_1",
            "name": "DeepSeek 默认",
            "api_base": "https://api.deepseek.com/v1",
            "api_key": "",
            "api_key_env": "AI_BUFFER_API_KEY",
            "model": "deepseek-chat",
            "timeout_sec": 12,
            "temperature": 0.1,
            "default_reasoning": "default",
        }
    ],
    "active_check_model_id": "model_1",
    "active_polish_model_id": "",  # empty = follow check model
    "check_reasoning_effort": "default",
    "polish_reasoning_effort": "default",
    "check_provider": {
        "name": "OpenAI兼容-极速查错",
        "api_base": "https://api.deepseek.com/v1",
        "api_key": "",
        "api_key_env": "AI_BUFFER_API_KEY",
        "model": "deepseek-chat",
        "timeout_sec": 12,
        "temperature": 0.1,
    },
    "polish_provider": {
        "name": "润色模型（留空则复用查错模型）",
        "api_base": "",
        "api_key": "",
        "api_key_env": "",
        "model": "",
        "timeout_sec": 20,
        "temperature": 0.3,
    },
    "excluded_processes": [
        "cmd.exe",
        "powershell.exe",
        "pwsh.exe",
        "WindowsTerminal.exe",
        "conhost.exe",
        "KeePass.exe",
        "KeePassXC.exe",
        "1Password.exe",
        "Bitwarden.exe",
    ],
    "check_system_prompt": (
        "你是一个中文输入法实时错别字与表述校对助手。请仔细检查用户输入的中文文本，重点识别："
        "1) 同音/近音错别字（如 在/再、的/地/得、做/作、以/已、那/哪、必须/必需、an/ang/en/eng/in/ing 混淆等）；"
        "2) 明显错字、多字、漏字；3) 严重语病或错误搭配。\n\n"
        "要求：\n- 保持原意和风格，不要过度改写。\n- 严格只输出 JSON 对象，不要 markdown 代码块或额外解释。\n"
        '- 格式：{"issues":[{"original":"原文片段","suggestion":"建议替换","type":"错别字|用词|语病","reason":"简短原因（20字内）","start":0,"end":1}],'
        '"polished":"自然流畅的润色版本（若原句已很好则与原文相同）"}\n'
        "- start 和 end 是原文字符级 0-based 左闭右开索引，且原文本[start:end]必须精确等于 original。\n"
        "- 若没有错误，issues 返回空数组 []。"
    ),
    "polish_system_prompt": (
        "你是一个中文写作润色助手。请在严格保留原意的前提下，修正错别字、理顺语序、提升表达清晰度与自然度。\n\n"
        "要求：\n- 严格只输出 JSON 对象，不要 markdown 代码块或额外解释。\n"
        '- 格式：{"issues":[{"original":"原文片段","suggestion":"建议替换","type":"润色|错别字|表达","reason":"简短原因（20字内）","start":0,"end":1}],'
        '"polished":"润色后的完整文本"}'
    ),
}

PRESETS = {
    "DeepSeek": ("https://api.deepseek.com/v1", "deepseek-chat"),
    "Gemini (OpenAI兼容)": ("https://generativelanguage.googleapis.com/v1beta/openai", "gemini-2.0-flash"),
    "OpenAI": ("https://api.openai.com/v1", "gpt-4o-mini"),
    "硅基流动 SiliconFlow": ("https://api.siliconflow.cn/v1", "Qwen/Qwen2.5-7B-Instruct"),
    "本地 Ollama": ("http://127.0.0.1:11434/v1", "qwen2.5:7b"),
}


def _migrate_models_if_needed(cfg: Dict[str, Any]) -> None:
    models = cfg.get("models")
    if isinstance(models, list) and len(models) > 0:
        # Ensure every profile has an id and defaults
        valid_ids = set()
        for i, m in enumerate(models):
            if not isinstance(m, dict):
                continue
            if not m.get("id"):
                m["id"] = f"model_{i + 1}"
            m.setdefault("name", m.get("model") or m["id"])
            m.setdefault("api_base", "")
            m.setdefault("api_key", "")
            m.setdefault("api_key_env", "")
            m.setdefault("model", "")
            m.setdefault("timeout_sec", 15)
            m.setdefault("temperature", 0.1)
            m.setdefault("default_reasoning", "default")
            valid_ids.add(m["id"])
        if cfg.get("active_check_model_id") not in valid_ids and models:
            cfg["active_check_model_id"] = models[0]["id"]
        if cfg.get("active_polish_model_id") and cfg.get("active_polish_model_id") not in valid_ids:
            cfg["active_polish_model_id"] = ""
        return

    # Seamless one-time migration from legacy check_provider / polish_provider
    new_models: List[Dict[str, Any]] = []
    cp = cfg.get("check_provider") or {}
    if cp.get("api_base") or cp.get("model"):
        c_name = cp.get("model") or cp.get("name") or "默认查错模型"
        new_models.append(
            {
                "id": "model_1",
                "name": str(c_name),
                "api_base": str(cp.get("api_base") or "").strip(),
                "api_key": str(cp.get("api_key") or "").strip(),
                "api_key_env": str(cp.get("api_key_env") or "").strip(),
                "model": str(cp.get("model") or "").strip(),
                "timeout_sec": float(cp.get("timeout_sec") or 15),
                "temperature": float(cp.get("temperature") if cp.get("temperature") is not None else 0.1),
                "default_reasoning": "default",
            }
        )

    pp = cfg.get("polish_provider") or {}
    same_as_check = (
        str(pp.get("api_base") or "").strip().rstrip("/") == str(cp.get("api_base") or "").strip().rstrip("/")
        and str(pp.get("model") or "").strip() == str(cp.get("model") or "").strip()
        and str(pp.get("api_key") or "").strip() == str(cp.get("api_key") or "").strip()
    )
    polish_id = ""
    if (pp.get("api_base") or pp.get("model")) and not same_as_check:
        pid = _make_profile_id(new_models)
        polish_id = pid
        new_models.append(
            {
                "id": pid,
                "name": str(pp.get("model") or pp.get("name") or "润色模型"),
                "api_base": str(pp.get("api_base") or cp.get("api_base") or "").strip(),
                "api_key": str(pp.get("api_key") or cp.get("api_key") or "").strip(),
                "api_key_env": str(pp.get("api_key_env") or cp.get("api_key_env") or "").strip(),
                "model": str(pp.get("model") or cp.get("model") or "").strip(),
                "timeout_sec": float(pp.get("timeout_sec") or 20),
                "temperature": float(pp.get("temperature") if pp.get("temperature") is not None else 0.3),
                "default_reasoning": "default",
            }
        )

    if not new_models:
        new_models = json.loads(json.dumps(DEFAULT_CONFIG["models"]))
    cfg["models"] = new_models
    cfg["active_check_model_id"] = new_models[0]["id"]
    cfg["active_polish_model_id"] = polish_id
    cfg.setdefault("check_reasoning_effort", "default")
    cfg.setdefault("polish_reasoning_effort", "default")


def load_config() -> Dict[str, Any]:
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    had_models = False
    if os.path.exists(CONFIG_PATH):
        try:
            with open(CONFIG_PATH, "r", encoding="utf-8") as f:
                user_cfg = json.load(f)
            had_models = isinstance(user_cfg.get("models"), list) and len(user_cfg.get("models")) > 0
            for k, v in user_cfg.items():
                if isinstance(v, dict) and isinstance(cfg.get(k), dict):
                    cfg[k].update(v)
                else:
                    cfg[k] = v
        except Exception as e:
            log_msg(f"load_config error: {e}")
    if not had_models:
        # Remove default dummy models list so migration pulls legacy check_provider/polish_provider
        cfg["models"] = []
    _migrate_models_if_needed(cfg)
    if cfg.get("theme") not in THEMES:
        cfg["theme"] = "dark"
    return cfg


def save_config(cfg: Dict[str, Any]) -> None:
    tmp = CONFIG_PATH + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(cfg, f, ensure_ascii=False, indent=2)
    os.replace(tmp, CONFIG_PATH)


def find_model_profile(cfg: Dict[str, Any], model_id: str) -> Optional[Dict[str, Any]]:
    for m in cfg.get("models", []):
        if isinstance(m, dict) and m.get("id") == model_id:
            return m
    return None


def resolve_provider(
    cfg: Dict[str, Any],
    task: str,
    profile_override: Optional[Dict[str, Any]] = None,
    effort_override: Optional[str] = None,
) -> Dict[str, Any]:
    if profile_override is not None:
        prof = dict(profile_override)
        effort = effort_override if effort_override is not None else prof.get("default_reasoning", "default")
    else:
        chk_id = str(cfg.get("active_check_model_id") or "")
        pol_id = str(cfg.get("active_polish_model_id") or "")
        chosen_id = (pol_id or chk_id) if task == "polish" else chk_id
        found = find_model_profile(cfg, chosen_id) or (cfg.get("models", [{}])[0] if cfg.get("models") else {})
        prof = dict(found or cfg.get("check_provider", {}))
        task_effort = cfg.get("polish_reasoning_effort" if task == "polish" else "check_reasoning_effort", "default")
        if effort_override is not None:
            effort = effort_override
        elif task_effort and task_effort != "default":
            effort = task_effort
        else:
            effort = prof.get("default_reasoning", "default")

    api_key = (prof.get("api_key") or "").strip()
    env_name = (prof.get("api_key_env") or "").strip()
    if not api_key and env_name:
        api_key = (os.environ.get(env_name) or "").strip()
    prof["resolved_api_key"] = api_key
    api_base = (prof.get("api_base") or "").strip().rstrip("/")
    prof["api_base"] = api_base
    prof["reasoning_effort"] = str(effort or "default").strip().lower()
    is_local = any(h in api_base for h in ("127.0.0.1", "localhost", "::1"))
    prof["is_local"] = is_local
    return prof


# ---------------------------------------------------------------------------
# AI Calling & Issue Normalization
# ---------------------------------------------------------------------------
def extract_json_object(raw: str) -> Dict[str, Any]:
    s = (raw or "").strip()
    # Strip markdown fences if model ignored instructions
    m = re.search(r"```(?:json)?\s*([\s\S]*?)```", s, re.IGNORECASE)
    if m:
        s = m.group(1).strip()
    try:
        obj = json.loads(s)
        if isinstance(obj, dict):
            return obj
    except Exception:
        pass
    first = s.find("{")
    last = s.rfind("}")
    if first != -1 and last > first:
        obj = json.loads(s[first : last + 1])
        if isinstance(obj, dict):
            return obj
    raise ValueError("AI 返回内容无法解析为 JSON")


def build_diff_issues(original: str, revised: str, kind: str = "润色", reason: str = "润色优化") -> List[Dict[str, Any]]:
    """Builds non-overlapping character-level diff issues so polish results also render inline."""
    if not original or not revised or original == revised:
        return []
    sm = difflib.SequenceMatcher(None, original, revised, autojunk=False)
    out: List[Dict[str, Any]] = []
    for tag, i1, i2, j1, j2 in sm.get_opcodes():
        if tag == "equal":
            continue
        out.append(
            {
                "original": original[i1:i2],
                "suggestion": revised[j1:j2],
                "type": kind,
                "reason": reason,
                "start": i1,
                "end": i2,
                "decision": "pending",
            }
        )
    return out


def normalize_issues(text: str, raw_issues: Any) -> List[Dict[str, Any]]:
    if not isinstance(raw_issues, list):
        return []
    result: List[Dict[str, Any]] = []
    used_spans: List[Tuple[int, int]] = []
    search_cursor = 0

    for item in raw_issues:
        if not isinstance(item, dict):
            continue
        orig = str(item.get("original") or "")
        sugg = str(item.get("suggestion") if item.get("suggestion") is not None else "")
        if not orig or orig == sugg:
            continue
        start = item.get("start")
        end = item.get("end")
        valid = (
            isinstance(start, int)
            and isinstance(end, int)
            and 0 <= start < end <= len(text)
            and text[start:end] == orig
        )
        if not valid:
            pos = text.find(orig, search_cursor)
            if pos == -1:
                pos = text.find(orig)
            if pos == -1:
                continue
            start, end = pos, pos + len(orig)
        # Skip overlapping spans
        if any(not (end <= us or start >= ue) for us, ue in used_spans):
            continue
        used_spans.append((start, end))
        search_cursor = max(search_cursor, end)
        result.append(
            {
                "original": orig,
                "suggestion": sugg,
                "type": str(item.get("type") or "错别字"),
                "reason": str(item.get("reason") or ""),
                "start": start,
                "end": end,
                "decision": "pending",  # pending | accept | skip
            }
        )

    result.sort(key=lambda x: (x["start"], x["end"]))
    return result


# Built-in lightweight mock checker so users can test UX before adding an API key
MOCK_RULES = [
    (r"在次", "再次", "错别字", "表示“又一次”，应为“再”"),
    (r"在见", "再见", "错别字", "常见固定搭配，应为“再见”"),
    (r"在来", "再来", "错别字", "表示重复动作，应为“再”"),
    (r"在说", "再说", "错别字", "表示补充或推迟，应为“再说”"),
    (r"做业", "作业", "错别字", "固定词组应为“作业”"),
    (r"工做", "工作", "错别字", "固定词组应为“工作”"),
    (r"已后", "以后", "错别字", "时间方位应为“以后”"),
    (r"已前", "以前", "错别字", "时间方位应为“以前”"),
    (r"以经", "已经", "错别字", "副词应为“已经”"),
    (r"必需要", "必须要", "错别字", "动词副词用法应为“必须”"),
    (r"因该", "应该", "错别字", "固定词组应为“应该”"),
    (r"帐号", "账号", "用词", "规范用字建议为“账号”"),
    (r"登陆", "登录", "用词", "进入系统/账号应用“登录”"),
    (r"迫不急待", "迫不及待", "错别字", "成语应为“迫不及待”"),
    (r"走得快|跑的快", "跑得快", "错别字", "动作程度补语应用“得”"),
    (r"仔细的看", "仔细地看", "错别字", "修饰动词应用“地”"),
    (r"慢慢的走", "慢慢地走", "错别字", "修饰动词应用“地”"),
    (r"哪么", "那么", "错别字", "连词/代词应为“那么”"),
]


def run_mock_check(text: str, task: str) -> Dict[str, Any]:
    time.sleep(0.22)
    issues = []
    for pat, repl, typ, reason in MOCK_RULES:
        for m in re.finditer(pat, text):
            if m.group(0) == repl:
                continue
            issues.append(
                {
                    "original": m.group(0),
                    "suggestion": repl,
                    "type": typ,
                    "reason": f"[演示模式] {reason}",
                    "start": m.start(),
                    "end": m.end(),
                }
            )
    norm = normalize_issues(text, issues)
    polished = apply_issues(text, norm, accept_all=True)
    if task == "polish" and polished == text and not text.endswith(("。", "！", "？")):
        polished = text + "。"
    return {
        "issues": norm,
        "polished": polished,
        "used_mock": True,
        "latency_ms": 220,
        "model_label": "本地演示 Mock（未填 API Key）",
    }


def apply_issues(text: str, issues: List[Dict[str, Any]], accept_all: bool = False) -> str:
    if not issues:
        return text
    parts: List[str] = []
    cursor = 0
    for iss in issues:
        s, e = iss["start"], iss["end"]
        if s < cursor:
            continue
        parts.append(text[cursor:s])
        if accept_all or iss.get("decision") == "accept":
            parts.append(iss["suggestion"])
        else:
            parts.append(text[s:e])
        cursor = e
    parts.append(text[cursor:])
    return "".join(parts)


# ---------------------------------------------------------------------------
# Thread-safe HTTP/HTTPS Keep-Alive Connection Pool
# ---------------------------------------------------------------------------
class _KeepAlivePool:
    def __init__(self, max_idle_sec: float = 120.0) -> None:
        self._lock = threading.Lock()
        self._idle: Dict[Tuple[str, str, int], List[Tuple[http.client.HTTPConnection, float]]] = {}
        self._max_idle_sec = max_idle_sec
        self._ssl_ctx = ssl.create_default_context()
        self._prewarmed_keys: Dict[Tuple[str, str, int], float] = {}

    def _new_conn(self, scheme: str, host: str, port: int, timeout: float) -> http.client.HTTPConnection:
        if scheme == "https":
            return http.client.HTTPSConnection(host, port, timeout=timeout, context=self._ssl_ctx)
        return http.client.HTTPConnection(host, port, timeout=timeout)

    def _checkout(self, key: Tuple[str, str, int], timeout: float) -> Tuple[http.client.HTTPConnection, bool]:
        now = time.monotonic()
        with self._lock:
            bucket = self._idle.get(key)
            while bucket:
                conn, last_used = bucket.pop()
                if now - last_used <= self._max_idle_sec and conn.sock is not None:
                    try:
                        conn.timeout = timeout
                        if conn.sock:
                            conn.sock.settimeout(timeout)
                    except Exception:
                        pass
                    return conn, True
                try:
                    conn.close()
                except Exception:
                    pass
        return self._new_conn(key[0], key[1], key[2], timeout), False

    def _checkin(self, key: Tuple[str, str, int], conn: http.client.HTTPConnection) -> None:
        if conn.sock is None:
            try:
                conn.close()
            except Exception:
                pass
            return
        with self._lock:
            bucket = self._idle.setdefault(key, [])
            if len(bucket) < 4:
                bucket.append((conn, time.monotonic()))
            else:
                try:
                    conn.close()
                except Exception:
                    pass

    def post_json(
        self, url: str, body_bytes: bytes, headers: Dict[str, str], timeout: float
    ) -> Tuple[int, str, str, bool]:
        """Returns (status_code, reason, body_text, reused_conn)."""
        parts = urllib.parse.urlsplit(url)
        scheme = parts.scheme.lower()
        host = parts.hostname or ""
        port = parts.port or (443 if scheme == "https" else 80)
        path = parts.path or "/"
        if parts.query:
            path += "?" + parts.query
        key = (scheme, host, port)

        req_headers = dict(headers)
        req_headers["Connection"] = "keep-alive"
        req_headers["Content-Length"] = str(len(body_bytes))

        for attempt in range(2):
            conn, reused = self._checkout(key, timeout)
            if attempt > 0:
                # Forced fresh connection after stale keep-alive drop
                try:
                    conn.close()
                except Exception:
                    pass
                conn = self._new_conn(scheme, host, port, timeout)
                reused = False
            try:
                conn.request("POST", path, body=body_bytes, headers=req_headers)
                resp = conn.getresponse()
                raw = resp.read()
                status, reason = resp.status, resp.reason
                should_close = (resp.getheader("Connection") or "").lower() == "close" or resp.will_close
                if should_close:
                    try:
                        conn.close()
                    except Exception:
                        pass
                else:
                    self._checkin(key, conn)
                return status, reason, raw.decode("utf-8", errors="replace"), reused
            except (
                http.client.RemoteDisconnected,
                http.client.BadStatusLine,
                http.client.ResponseNotReady,
                BrokenPipeError,
                ConnectionResetError,
                ConnectionAbortedError,
            ) as e:
                try:
                    conn.close()
                except Exception:
                    pass
                if attempt == 0 and reused:
                    continue
                raise e
            except Exception as e:
                try:
                    conn.close()
                except Exception:
                    pass
                raise e
        raise RuntimeError("HTTP request failed after retry")

    def prewarm(self, api_base: str, timeout: float = 6.0) -> None:
        if not api_base:
            return
        parts = urllib.parse.urlsplit(api_base)
        scheme = parts.scheme.lower()
        host = parts.hostname or ""
        if not host or scheme not in ("http", "https"):
            return
        port = parts.port or (443 if scheme == "https" else 80)
        key = (scheme, host, port)
        now = time.monotonic()
        with self._lock:
            # Already have an idle connection or recently warmed
            bucket = self._idle.get(key)
            if bucket and (now - bucket[-1][1] <= self._max_idle_sec):
                return
            if now - self._prewarmed_keys.get(key, 0.0) < 25.0:
                return
            self._prewarmed_keys[key] = now

        def _worker():
            try:
                conn = self._new_conn(scheme, host, port, timeout)
                conn.connect()
                self._checkin(key, conn)
            except Exception:
                pass

        threading.Thread(target=_worker, daemon=True).start()


_HTTP_POOL = _KeepAlivePool()


def call_ai(
    text: str,
    cfg: Dict[str, Any],
    task: str = "check",
    profile_override: Optional[Dict[str, Any]] = None,
    effort_override: Optional[str] = None,
) -> Dict[str, Any]:
    provider = resolve_provider(cfg, task, profile_override=profile_override, effort_override=effort_override)
    api_key = provider["resolved_api_key"]
    api_base = provider["api_base"]
    model = (provider.get("model") or "").strip()
    effort = provider.get("reasoning_effort", "default")

    if (not api_key and not provider["is_local"]) or not api_base or not model:
        if cfg.get("mock_mode_when_no_key", True):
            return run_mock_check(text, task)
        raise RuntimeError("尚未配置 AI API Base / Model / API Key，请点击“⚙”进行设置。")

    url = api_base.rstrip("/") + "/chat/completions"
    sys_prompt = cfg.get("polish_system_prompt" if task == "polish" else "check_system_prompt", "")
    user_content = f"请{'润色并检查' if task == 'polish' else '检查'}以下文本：\n{text}"

    payload: Dict[str, Any] = {
        "model": model,
        "temperature": float(provider.get("temperature", 0.1 if task == "check" else 0.3)),
        "messages": [
            {"role": "system", "content": sys_prompt},
            {"role": "user", "content": user_content},
        ],
    }
    sent_effort = effort if (effort and effort != "default") else None
    if sent_effort:
        payload["reasoning_effort"] = sent_effort

    headers = {
        "Content-Type": "application/json",
        "Accept": "application/json",
    }
    if api_key:
        headers["Authorization"] = f"Bearer {api_key}"
    elif provider["is_local"]:
        headers["Authorization"] = "Bearer ollama"

    timeout_sec = float(provider.get("timeout_sec", 15))
    t0 = time.perf_counter()

    def _do_post(pl: Dict[str, Any]) -> Tuple[int, str, str, bool]:
        raw = json.dumps(pl, ensure_ascii=False).encode("utf-8")
        return _HTTP_POOL.post_json(url, raw, headers, timeout_sec)

    effort_ignored = False
    try:
        status, reason, body, reused = _do_post(payload)
        if status >= 400:
            if (
                status == 400
                and sent_effort
                and any(k in body.lower() for k in ("reasoning", "unknown", "invalid", "not support", "unrecognized"))
            ):
                payload.pop("reasoning_effort", None)
                effort_ignored = True
                status, reason, body, reused = _do_post(payload)
            if status >= 400:
                raise RuntimeError(f"API HTTP {status}: {body[:350] or reason}")
    except RuntimeError:
        raise
    except Exception as e:
        raise RuntimeError(f"请求 AI 失败: {e}")

    latency_ms = int((time.perf_counter() - t0) * 1000)
    data = json.loads(body)
    content = data["choices"][0]["message"]["content"]
    parsed = extract_json_object(content)
    issues = normalize_issues(text, parsed.get("issues", []))
    polished = str(parsed.get("polished") or "").strip() or apply_issues(text, issues, accept_all=True)

    tags = []
    if reused:
        tags.append("复用连接")
    else:
        tags.append("新建连接")
    if sent_effort and not effort_ignored:
        tags.append(f"思考:{sent_effort}")
    elif effort_ignored:
        tags.append("已忽略思考参数")
    tag_str = "·" + "·".join(tags)

    return {
        "issues": issues,
        "polished": polished,
        "used_mock": False,
        "reused_conn": reused,
        "latency_ms": latency_ms,
        "model_label": f"{model}{tag_str} ({latency_ms}ms)",
    }


# ---------------------------------------------------------------------------
# Queue File Watcher Thread
# ---------------------------------------------------------------------------
class QueueWatcher(threading.Thread):
    def __init__(self, event_q: "queue.Queue[Dict[str, Any]]") -> None:
        super().__init__(daemon=True)
        self.event_q = event_q
        self.running = True
        self.offset = 0
        self._init_file()

    def _init_file(self) -> None:
        os.makedirs(os.path.dirname(QUEUE_PATH), exist_ok=True)
        # Start fresh from current EOF so stale old lines aren't replayed on startup
        if os.path.exists(QUEUE_PATH):
            try:
                self.offset = os.path.getsize(QUEUE_PATH)
            except Exception:
                self.offset = 0
        else:
            with open(QUEUE_PATH, "w", encoding="utf-8") as f:
                f.write("")
            self.offset = 0

    def run(self) -> None:
        while self.running:
            try:
                if os.path.exists(QUEUE_PATH):
                    size = os.path.getsize(QUEUE_PATH)
                    if size < self.offset:
                        self.offset = 0
                    if size > self.offset:
                        with open(QUEUE_PATH, "r", encoding="utf-8", errors="replace") as f:
                            f.seek(self.offset)
                            chunk = f.read()
                            self.offset = f.tell()
                        for line in chunk.splitlines():
                            line = line.lstrip("\ufeff").strip()
                            if not line:
                                continue
                            try:
                                evt = json.loads(line)
                                if isinstance(evt, dict):
                                    self.event_q.put(evt)
                            except Exception as e:
                                log_msg(f"bad queue json: {e} | {line[:120]}")
            except Exception as e:
                log_msg(f"watcher err: {e}")
            time.sleep(0.025)


# ---------------------------------------------------------------------------
# Settings Dialog
# ---------------------------------------------------------------------------
def _configure_ttk_theme(style: ttk.Style, t: Dict[str, str]) -> None:
    try:
        style.theme_use("clam")
    except Exception:
        pass
    style.configure("AI.TNotebook", background=t["bg"], borderwidth=0)
    style.configure(
        "AI.TNotebook.Tab",
        background=t["card_bg"],
        foreground=t["muted"],
        padding=(14, 6),
        borderwidth=0,
        font=("Microsoft YaHei UI", 9, "bold"),
    )
    style.map(
        "AI.TNotebook.Tab",
        background=[("selected", t["accent"])],
        foreground=[("selected", t["accent_fg"])],
    )
    style.configure(
        "AI.TCombobox",
        fieldbackground=t["input_bg"],
        background=t["btn_bg"],
        foreground=t["fg"],
        arrowcolor=t["fg"],
        bordercolor=t["border"],
        lightcolor=t["border"],
        darkcolor=t["border"],
    )
    style.map(
        "AI.TCombobox",
        fieldbackground=[("readonly", t["input_bg"])],
        foreground=[("readonly", t["fg"])],
        selectbackground=[("readonly", t["input_bg"])],
        selectforeground=[("readonly", t["fg"])],
    )


class SettingsDialog(tk.Toplevel):
    def __init__(self, parent: tk.Tk, cfg: Dict[str, Any], on_save, on_preview_theme=None) -> None:
        super().__init__(parent)
        self.title("AI 缓存校对 · 独立设置")
        self.cfg = json.loads(json.dumps(cfg))
        _migrate_models_if_needed(self.cfg)
        self.models: List[Dict[str, Any]] = json.loads(json.dumps(self.cfg.get("models", [])))
        self.on_save = on_save
        self.on_preview_theme = on_preview_theme
        self.selected_model_idx: int = 0
        self.attributes("-topmost", True)
        self.resizable(False, False)

        self.style = ttk.Style(self)
        self._init_vars()
        self._build_ui()
        self._center_window()

    def _init_vars(self) -> None:
        c = self.cfg
        self.v_theme = tk.StringVar(value=c.get("theme", "dark"))
        self.v_chk_model_sel = tk.StringVar()
        self.v_pol_model_sel = tk.StringVar()
        self.v_chk_effort = tk.StringVar(value=reasoning_label(c.get("check_reasoning_effort", "default")))
        self.v_pol_effort = tk.StringVar(value=reasoning_label(c.get("polish_reasoning_effort", "default")))

        self.v_min_chars = tk.StringVar(value=str(c.get("min_chars_for_ai", 3)))
        self.v_puncts = tk.StringVar(value=str(c.get("sentence_end_chars", "。！？，；!?,;")))
        self.v_auto_sent = tk.BooleanVar(value=bool(c.get("auto_check_on_sentence_end", True)))
        self.v_auto_commit = tk.BooleanVar(value=bool(c.get("auto_commit_when_no_issues", True)))
        self.v_follow_caret = tk.BooleanVar(value=bool(c.get("follow_caret", True)))
        self.v_mock = tk.BooleanVar(value=bool(c.get("mock_mode_when_no_key", True)))
        self.v_commit_method = tk.StringVar(value=c.get("commit_method", "clipboard"))
        self.v_enter_action = tk.StringVar(value=c.get("buffered_enter_action", "check"))
        self.v_excl = tk.StringVar(value=", ".join(c.get("excluded_processes", [])))

        # Model editor fields
        self.v_m_name = tk.StringVar()
        self.v_m_base = tk.StringVar()
        self.v_m_model = tk.StringVar()
        self.v_m_key = tk.StringVar()
        self.v_m_show_key = tk.BooleanVar(value=False)
        self.v_m_env = tk.StringVar()
        self.v_m_timeout = tk.StringVar()
        self.v_m_temp = tk.StringVar()
        self.v_m_effort = tk.StringVar(value=reasoning_label("default"))

    def _model_display(self, m: Dict[str, Any]) -> str:
        name = (m.get("name") or "").strip() or (m.get("model") or "未命名")
        mid = (m.get("model") or "").strip()
        if mid and mid != name:
            return f"{name}  [{mid}]"
        return name

    def _build_ui(self) -> None:
        # Preserve active tab index if rebuilding for theme switch
        cur_tab = 0
        if hasattr(self, "nb") and self.nb.winfo_exists():
            try:
                cur_tab = self.nb.index(self.nb.select())
            except Exception:
                cur_tab = 0
        for child in self.winfo_children():
            child.destroy()

        t = THEMES.get(self.v_theme.get(), THEMES["dark"])
        bg, fg, card_bg, entry_bg = t["bg"], t["fg"], t["card_bg"], t["input_bg"]
        accent, muted, btn_bg = t["accent"], t["muted"], t["btn_bg"]

        self.configure(bg=bg)
        _configure_ttk_theme(self.style, t)

        # Style Combobox popdown listbox
        self.option_add("*TCombobox*Listbox.background", entry_bg)
        self.option_add("*TCombobox*Listbox.foreground", fg)
        self.option_add("*TCombobox*Listbox.selectBackground", accent)
        self.option_add("*TCombobox*Listbox.selectForeground", t["accent_fg"])

        wrapper = tk.Frame(self, bg=bg, padx=14, pady=12)
        wrapper.pack(fill="both", expand=True)

        self.nb = ttk.Notebook(wrapper, style="AI.TNotebook")
        self.nb.pack(fill="both", expand=True)

        tab_main = tk.Frame(self.nb, bg=bg, padx=12, pady=12)
        tab_models = tk.Frame(self.nb, bg=bg, padx=12, pady=12)
        self.nb.add(tab_main, text="  常用与模型选择  ")
        self.nb.add(tab_models, text="  模型库管理（单独设置）  ")

        # ---------------- TAB 1: Main & Selection ----------------
        r = 0
        tk.Label(tab_main, text="── 外观主题（实时切换）──", bg=bg, fg=accent, font=("Microsoft YaHei UI", 9, "bold")).grid(
            row=r, column=0, columnspan=4, sticky="w", pady=(0, 4)
        )
        r += 1
        th_f = tk.Frame(tab_main, bg=bg)
        th_f.grid(row=r, column=0, columnspan=4, sticky="w", pady=(0, 8))
        for k, lbl in [("dark", "深色模式"), ("black", "纯黑模式 (OLED)"), ("light", "浅色模式")]:
            tk.Radiobutton(
                th_f,
                text=lbl,
                variable=self.v_theme,
                value=k,
                bg=bg,
                fg=fg,
                selectcolor=entry_bg,
                activebackground=bg,
                activeforeground=fg,
                font=("Microsoft YaHei UI", 9),
                command=self._on_theme_change,
            ).pack(side="left", padx=(0, 16))
        r += 1

        tk.Label(tab_main, text="── 选择任务所用模型与思考深度 ──", bg=bg, fg=t["green"], font=("Microsoft YaHei UI", 9, "bold")).grid(
            row=r, column=0, columnspan=4, sticky="w", pady=(2, 4)
        )
        r += 1

        effort_labels = [v for _, v in REASONING_OPTIONS]

        # Check model row
        tk.Label(tab_main, text="查错模型：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), width=10, anchor="e").grid(
            row=r, column=0, sticky="e", pady=4
        )
        self.cb_chk_model = ttk.Combobox(tab_main, textvariable=self.v_chk_model_sel, state="readonly", width=30, style="AI.TCombobox")
        self.cb_chk_model.grid(row=r, column=1, sticky="we", padx=6, pady=4)
        tk.Label(tab_main, text="思考深度：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9)).grid(row=r, column=2, sticky="e", padx=(8, 2))
        self.cb_chk_effort = ttk.Combobox(tab_main, textvariable=self.v_chk_effort, values=effort_labels, state="readonly", width=20, style="AI.TCombobox")
        self.cb_chk_effort.grid(row=r, column=3, sticky="we", padx=(2, 4), pady=4)
        tk.Button(
            tab_main, text="测试", bg=btn_bg, fg=t["accent"], relief="flat", padx=8, pady=2, font=("Microsoft YaHei UI", 8), cursor="hand2",
            command=lambda: self._test_task("check"),
        ).grid(row=r, column=4, padx=(4, 0))
        r += 1

        # Polish model row
        tk.Label(tab_main, text="润色模型：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), width=10, anchor="e").grid(
            row=r, column=0, sticky="e", pady=4
        )
        self.cb_pol_model = ttk.Combobox(tab_main, textvariable=self.v_pol_model_sel, state="readonly", width=30, style="AI.TCombobox")
        self.cb_pol_model.grid(row=r, column=1, sticky="we", padx=6, pady=4)
        tk.Label(tab_main, text="思考深度：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9)).grid(row=r, column=2, sticky="e", padx=(8, 2))
        self.cb_pol_effort = ttk.Combobox(tab_main, textvariable=self.v_pol_effort, values=effort_labels, state="readonly", width=20, style="AI.TCombobox")
        self.cb_pol_effort.grid(row=r, column=3, sticky="we", padx=(2, 4), pady=4)
        tk.Button(
            tab_main, text="测试", bg=btn_bg, fg=t["green"], relief="flat", padx=8, pady=2, font=("Microsoft YaHei UI", 8), cursor="hand2",
            command=lambda: self._test_task("polish"),
        ).grid(row=r, column=4, padx=(4, 0))
        r += 1

        tk.Label(
            tab_main,
            text="提示：查错建议选低延迟模型并将思考深度设为 none 或 low；润色可选更强模型或 medium/high。",
            bg=bg,
            fg=muted,
            font=("Microsoft YaHei UI", 8),
            anchor="w",
        ).grid(row=r, column=0, columnspan=5, sticky="w", pady=(0, 10))
        r += 1

        tk.Label(tab_main, text="── 行为与提交 ──", bg=bg, fg=t["yellow"], font=("Microsoft YaHei UI", 9, "bold")).grid(
            row=r, column=0, columnspan=5, sticky="w", pady=(0, 4)
        )
        r += 1

        tk.Label(tab_main, text="最小触发字数：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), anchor="e").grid(row=r, column=0, sticky="e", pady=3)
        tk.Entry(tab_main, textvariable=self.v_min_chars, bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=8, font=("Consolas", 9)).grid(
            row=r, column=1, sticky="w", padx=6, ipady=3, pady=3
        )
        tk.Label(tab_main, text="触发查错标点：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), anchor="e").grid(row=r, column=2, sticky="e", padx=(8, 2), pady=3)
        tk.Entry(tab_main, textvariable=self.v_puncts, bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=20, font=("Microsoft YaHei UI", 9)).grid(
            row=r, column=3, columnspan=2, sticky="we", padx=(2, 0), ipady=3, pady=3
        )
        r += 1

        tk.Label(tab_main, text="排除进程：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), anchor="e").grid(row=r, column=0, sticky="e", pady=3)
        tk.Entry(tab_main, textvariable=self.v_excl, bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=54, font=("Consolas", 9)).grid(
            row=r, column=1, columnspan=4, sticky="we", padx=6, ipady=3, pady=3
        )
        r += 1

        opt_f = tk.Frame(tab_main, bg=bg)
        opt_f.grid(row=r, column=0, columnspan=5, sticky="w", pady=(6, 3))
        for text, var in [
            ("跟随输入光标", self.v_follow_caret),
            ("句末标点自动查错", self.v_auto_sent),
            ("无错误时自动提交", self.v_auto_commit),
            ("无 Key 启用演示 Mock", self.v_mock),
        ]:
            tk.Checkbutton(
                opt_f, text=text, variable=var, bg=bg, fg=fg, selectcolor=entry_bg, activebackground=bg, activeforeground=fg
            ).pack(side="left", padx=(0, 14))
        r += 1

        cm_f = tk.Frame(tab_main, bg=bg)
        cm_f.grid(row=r, column=0, columnspan=5, sticky="w", pady=3)
        tk.Label(cm_f, text="提交方式：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9)).pack(side="left")
        tk.Radiobutton(
            cm_f, text="剪贴板粘贴（推荐，自动还原）", variable=self.v_commit_method, value="clipboard",
            bg=bg, fg=fg, selectcolor=entry_bg, activebackground=bg, activeforeground=fg,
        ).pack(side="left", padx=8)
        tk.Radiobutton(
            cm_f, text="Unicode 逐字输入（不碰剪贴板）", variable=self.v_commit_method, value="unicode",
            bg=bg, fg=fg, selectcolor=entry_bg, activebackground=bg, activeforeground=fg,
        ).pack(side="left", padx=8)
        r += 1

        ea_f = tk.Frame(tab_main, bg=bg)
        ea_f.grid(row=r, column=0, columnspan=5, sticky="w", pady=3)
        tk.Label(ea_f, text="非输入态回车：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9)).pack(side="left")
        tk.Radiobutton(
            ea_f, text="先 AI 查错，无误后上屏", variable=self.v_enter_action, value="check",
            bg=bg, fg=fg, selectcolor=entry_bg, activebackground=bg, activeforeground=fg,
        ).pack(side="left", padx=8)
        tk.Radiobutton(
            ea_f, text="直接将缓冲内容上屏", variable=self.v_enter_action, value="commit",
            bg=bg, fg=fg, selectcolor=entry_bg, activebackground=bg, activeforeground=fg,
        ).pack(side="left", padx=8)

        # ---------------- TAB 2: Model Library Manager ----------------
        left = tk.Frame(tab_models, bg=bg)
        left.pack(side="left", fill="y", padx=(0, 12))
        tk.Label(left, text="已配置模型", bg=bg, fg=accent, font=("Microsoft YaHei UI", 9, "bold"), anchor="w").pack(fill="x", pady=(0, 4))

        self.model_lb = tk.Listbox(
            left,
            width=26,
            height=13,
            bg=card_bg,
            fg=fg,
            selectbackground=accent,
            selectforeground=t["accent_fg"],
            relief="flat",
            highlightthickness=1,
            highlightbackground=t["border"],
            exportselection=False,
            font=("Microsoft YaHei UI", 9),
        )
        self.model_lb.pack(fill="y", expand=True)
        self.model_lb.bind("<<ListboxSelect>>", self._on_model_select)

        lb_btns = tk.Frame(left, bg=bg)
        lb_btns.pack(fill="x", pady=(6, 0))
        tk.Button(lb_btns, text="+ 新增", bg=t["green"], fg=t["green_fg"], relief="flat", padx=7, pady=3, font=("Microsoft YaHei UI", 8, "bold"), command=self._add_model).pack(side="left", padx=(0, 3))
        tk.Button(lb_btns, text="复制", bg=btn_bg, fg=fg, relief="flat", padx=7, pady=3, font=("Microsoft YaHei UI", 8), command=self._dup_model).pack(side="left", padx=3)
        tk.Button(lb_btns, text="删除", bg=btn_bg, fg=t["red"], relief="flat", padx=7, pady=3, font=("Microsoft YaHei UI", 8), command=self._del_model).pack(side="left", padx=3)

        right = tk.Frame(tab_models, bg=bg)
        right.pack(side="left", fill="both", expand=True)

        pf = tk.Frame(right, bg=bg)
        pf.grid(row=0, column=0, columnspan=2, sticky="we", pady=(0, 6))
        tk.Label(pf, text="预设：", bg=bg, fg=muted, font=("Microsoft YaHei UI", 8)).pack(side="left")
        for label, (base, model) in PRESETS.items():
            tk.Button(
                pf, text=label, bg=btn_bg, fg=fg, relief="flat", padx=6, pady=1, font=("Microsoft YaHei UI", 8), cursor="hand2",
                command=lambda ba=base, mo=model, lb=label: self._apply_preset(lb, ba, mo),
            ).pack(side="left", padx=2)

        def mrow(row: int, label: str, var: tk.StringVar, show: str = "", width: int = 48) -> tk.Entry:
            tk.Label(right, text=label, bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), anchor="e", width=13).grid(
                row=row, column=0, sticky="e", pady=4, padx=(0, 6)
            )
            e = tk.Entry(right, textvariable=var, show=show, bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=width, font=("Consolas", 9))
            e.grid(row=row, column=1, sticky="we", ipady=3, pady=4)
            return e

        mrow(1, "显示名称：", self.v_m_name)
        mrow(2, "API Base URL：", self.v_m_base)
        mrow(3, "Model 名称：", self.v_m_model)

        tk.Label(right, text="API Key：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), anchor="e", width=13).grid(
            row=4, column=0, sticky="e", pady=4, padx=(0, 6)
        )
        key_f = tk.Frame(right, bg=bg)
        key_f.grid(row=4, column=1, sticky="we", pady=4)
        self.ent_m_key = tk.Entry(key_f, textvariable=self.v_m_key, show="*", bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=40, font=("Consolas", 9))
        self.ent_m_key.pack(side="left", fill="x", expand=True, ipady=3)
        tk.Checkbutton(
            key_f, text="显示", variable=self.v_m_show_key, bg=bg, fg=muted, selectcolor=entry_bg, activebackground=bg, activeforeground=fg,
            command=lambda: self.ent_m_key.config(show="" if self.v_m_show_key.get() else "*"),
        ).pack(side="left", padx=(4, 0))

        mrow(5, "环境变量名：", self.v_m_env)

        tk.Label(right, text="默认思考深度：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), anchor="e", width=13).grid(
            row=6, column=0, sticky="e", pady=4, padx=(0, 6)
        )
        self.cb_m_effort = ttk.Combobox(right, textvariable=self.v_m_effort, values=effort_labels, state="readonly", width=26, style="AI.TCombobox")
        self.cb_m_effort.grid(row=6, column=1, sticky="w", pady=4)

        num_f = tk.Frame(right, bg=bg)
        num_f.grid(row=7, column=0, columnspan=2, sticky="w", pady=4)
        tk.Label(num_f, text="超时(秒)：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9), width=13, anchor="e").pack(side="left", padx=(0, 6))
        tk.Entry(num_f, textvariable=self.v_m_timeout, bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=8, font=("Consolas", 9)).pack(side="left", ipady=3)
        tk.Label(num_f, text="温度(0~1)：", bg=bg, fg=fg, font=("Microsoft YaHei UI", 9)).pack(side="left", padx=(18, 6))
        tk.Entry(num_f, textvariable=self.v_m_temp, bg=entry_bg, fg=fg, insertbackground=fg, relief="flat", width=8, font=("Consolas", 9)).pack(side="left", ipady=3)

        m_act = tk.Frame(right, bg=bg)
        m_act.grid(row=8, column=0, columnspan=2, sticky="e", pady=(10, 0))
        tk.Button(m_act, text="测试此模型", bg=btn_bg, fg=accent, relief="flat", padx=10, pady=4, font=("Microsoft YaHei UI", 8, "bold"), command=self._test_current_model).pack(side="left", padx=4)
        tk.Button(m_act, text="应用到当前模型", bg=t["green"], fg=t["green_fg"], relief="flat", padx=12, pady=4, font=("Microsoft YaHei UI", 8, "bold"), command=self._save_current_model_editor).pack(side="left", padx=4)

        right.columnconfigure(1, weight=1)

        # ---------------- Footer ----------------
        self.status_lbl = tk.Label(wrapper, text="", bg=bg, fg=muted, font=("Microsoft YaHei UI", 8), anchor="w")
        self.status_lbl.pack(fill="x", pady=(8, 4))

        btn_f = tk.Frame(wrapper, bg=bg)
        btn_f.pack(fill="x")
        tk.Button(btn_f, text="打开 JSON", bg=btn_bg, fg=fg, relief="flat", padx=10, pady=5, font=("Microsoft YaHei UI", 8), command=self._open_json).pack(side="left")
        tk.Button(btn_f, text="保存生效", bg=accent, fg=t["accent_fg"], relief="flat", padx=16, pady=5, font=("Microsoft YaHei UI", 9, "bold"), command=self._save).pack(side="right", padx=(6, 0))
        tk.Button(btn_f, text="取消", bg=btn_bg, fg=fg, relief="flat", padx=12, pady=5, font=("Microsoft YaHei UI", 8), command=self._cancel).pack(side="right")

        self._refresh_model_lists()
        if self.models:
            self.selected_model_idx = max(0, min(self.selected_model_idx, len(self.models) - 1))
            self.model_lb.selection_clear(0, "end")
            self.model_lb.selection_set(self.selected_model_idx)
            self._load_model_to_editor(self.selected_model_idx)

        try:
            self.nb.select(cur_tab)
        except Exception:
            pass

    def _center_window(self) -> None:
        self.update_idletasks()
        sw, sh = self.winfo_screenwidth(), self.winfo_screenheight()
        w, h = self.winfo_width(), self.winfo_height()
        self.geometry(f"+{(sw - w)//2}+{(sh - h)//2}")

    def _on_theme_change(self) -> None:
        new_theme = self.v_theme.get()
        self.cfg["theme"] = new_theme
        if self.on_preview_theme:
            self.on_preview_theme(new_theme)
        self._build_ui()

    def _refresh_model_lists(self) -> None:
        self.model_lb.delete(0, "end")
        disp_list = []
        id_by_disp: Dict[str, str] = {}
        for m in self.models:
            d = self._model_display(m)
            # Disambiguate identical display names
            if d in id_by_disp:
                d = f"{d} ({m['id']})"
            self.model_lb.insert("end", d)
            disp_list.append(d)
            id_by_disp[d] = m["id"]
        self._id_by_disp = id_by_disp
        self._disp_by_id = {v: k for k, v in id_by_disp.items()}

        self.cb_chk_model["values"] = disp_list
        chk_id = self.cfg.get("active_check_model_id") or (self.models[0]["id"] if self.models else "")
        self.v_chk_model_sel.set(self._disp_by_id.get(chk_id, disp_list[0] if disp_list else ""))

        pol_list = ["（跟随查错模型）"] + disp_list
        self.cb_pol_model["values"] = pol_list
        pol_id = self.cfg.get("active_polish_model_id") or ""
        self.v_pol_model_sel.set(self._disp_by_id.get(pol_id, "（跟随查错模型）"))

    def _load_model_to_editor(self, idx: int) -> None:
        if not (0 <= idx < len(self.models)):
            return
        m = self.models[idx]
        self.v_m_name.set(str(m.get("name") or ""))
        self.v_m_base.set(str(m.get("api_base") or ""))
        self.v_m_model.set(str(m.get("model") or ""))
        self.v_m_key.set(str(m.get("api_key") or ""))
        self.v_m_env.set(str(m.get("api_key_env") or ""))
        self.v_m_timeout.set(str(m.get("timeout_sec", 15)))
        self.v_m_temp.set(str(m.get("temperature", 0.1)))
        self.v_m_effort.set(reasoning_label(str(m.get("default_reasoning") or "default")))

    def _read_editor_into_dict(self, base_id: str) -> Dict[str, Any]:
        try:
            timeout_v = max(2.0, float(self.v_m_timeout.get().strip() or 15))
        except Exception:
            timeout_v = 15.0
        try:
            temp_v = max(0.0, min(2.0, float(self.v_m_temp.get().strip() or 0.1)))
        except Exception:
            temp_v = 0.1
        name_v = self.v_m_name.get().strip() or self.v_m_model.get().strip() or base_id
        return {
            "id": base_id,
            "name": name_v,
            "api_base": self.v_m_base.get().strip(),
            "api_key": self.v_m_key.get().strip(),
            "api_key_env": self.v_m_env.get().strip(),
            "model": self.v_m_model.get().strip(),
            "timeout_sec": timeout_v,
            "temperature": temp_v,
            "default_reasoning": reasoning_code_from_label(self.v_m_effort.get()),
        }

    def _on_model_select(self, _event=None) -> None:
        sel = self.model_lb.curselection()
        if not sel:
            return
        idx = int(sel[0])
        self.selected_model_idx = idx
        self._load_model_to_editor(idx)

    def _save_current_model_editor(self) -> None:
        if not (0 <= self.selected_model_idx < len(self.models)):
            return
        mid = self.models[self.selected_model_idx]["id"]
        self.models[self.selected_model_idx] = self._read_editor_into_dict(mid)
        self._refresh_model_lists()
        self.model_lb.selection_clear(0, "end")
        self.model_lb.selection_set(self.selected_model_idx)
        t = THEMES.get(self.v_theme.get(), THEMES["dark"])
        self.status_lbl.config(text=f"已更新模型：{self.models[self.selected_model_idx]['name']}（别忘了点右下角“保存生效”）", fg=t["green"])

    def _add_model(self) -> None:
        nid = _make_profile_id(self.models)
        self.models.append(
            {
                "id": nid,
                "name": f"新模型 {len(self.models) + 1}",
                "api_base": "https://api.deepseek.com/v1",
                "api_key": "",
                "api_key_env": "",
                "model": "",
                "timeout_sec": 15,
                "temperature": 0.1,
                "default_reasoning": "default",
            }
        )
        self.selected_model_idx = len(self.models) - 1
        self._refresh_model_lists()
        self.model_lb.selection_clear(0, "end")
        self.model_lb.selection_set(self.selected_model_idx)
        self._load_model_to_editor(self.selected_model_idx)

    def _dup_model(self) -> None:
        if not (0 <= self.selected_model_idx < len(self.models)):
            return
        src = json.loads(json.dumps(self.models[self.selected_model_idx]))
        src["id"] = _make_profile_id(self.models)
        src["name"] = f"{src.get('name', '模型')} 副本"
        self.models.append(src)
        self.selected_model_idx = len(self.models) - 1
        self._refresh_model_lists()
        self.model_lb.selection_clear(0, "end")
        self.model_lb.selection_set(self.selected_model_idx)
        self._load_model_to_editor(self.selected_model_idx)

    def _del_model(self) -> None:
        if len(self.models) <= 1:
            messagebox.showinfo("提示", "至少保留一个模型配置。", parent=self)
            return
        if not (0 <= self.selected_model_idx < len(self.models)):
            return
        removed = self.models.pop(self.selected_model_idx)
        if self.cfg.get("active_check_model_id") == removed["id"]:
            self.cfg["active_check_model_id"] = self.models[0]["id"]
        if self.cfg.get("active_polish_model_id") == removed["id"]:
            self.cfg["active_polish_model_id"] = ""
        self.selected_model_idx = max(0, self.selected_model_idx - 1)
        self._refresh_model_lists()
        self.model_lb.selection_clear(0, "end")
        self.model_lb.selection_set(self.selected_model_idx)
        self._load_model_to_editor(self.selected_model_idx)

    def _apply_preset(self, label: str, base: str, model: str) -> None:
        self.v_m_name.set(label)
        self.v_m_base.set(base)
        self.v_m_model.set(model)
        t = THEMES.get(self.v_theme.get(), THEMES["dark"])
        self.status_lbl.config(text=f"已填入预设：{label} / {model}（请填写 API Key 后点“应用到当前模型”）", fg=t["accent"])

    def _build_cfg(self) -> Dict[str, Any]:
        # Commit any pending edits in the model editor if user is currently on tab 2
        if hasattr(self, "nb"):
            try:
                if self.nb.index(self.nb.select()) == 1 and 0 <= self.selected_model_idx < len(self.models):
                    mid = self.models[self.selected_model_idx]["id"]
                    self.models[self.selected_model_idx] = self._read_editor_into_dict(mid)
            except Exception:
                pass

        c = json.loads(json.dumps(self.cfg))
        c["theme"] = self.v_theme.get() if self.v_theme.get() in THEMES else "dark"
        c["models"] = json.loads(json.dumps(self.models))

        chk_sel = self.v_chk_model_sel.get()
        c["active_check_model_id"] = self._id_by_disp.get(chk_sel, self.models[0]["id"] if self.models else "")
        pol_sel = self.v_pol_model_sel.get()
        c["active_polish_model_id"] = "" if pol_sel == "（跟随查错模型）" else self._id_by_disp.get(pol_sel, "")

        c["check_reasoning_effort"] = reasoning_code_from_label(self.v_chk_effort.get())
        c["polish_reasoning_effort"] = reasoning_code_from_label(self.v_pol_effort.get())

        # Keep legacy fields loosely in sync for clarity/backward-compat
        chk_p = find_model_profile(c, c["active_check_model_id"]) or {}
        pol_p = find_model_profile(c, c["active_polish_model_id"]) or chk_p
        c["check_provider"] = {k: v for k, v in chk_p.items() if k not in ("id", "default_reasoning")}
        c["polish_provider"] = {k: v for k, v in pol_p.items() if k not in ("id", "default_reasoning")}

        try:
            c["min_chars_for_ai"] = max(1, int(self.v_min_chars.get().strip()))
        except Exception:
            c["min_chars_for_ai"] = 3
        c["sentence_end_chars"] = self.v_puncts.get()
        c["follow_caret"] = bool(self.v_follow_caret.get())
        c["buffered_enter_action"] = self.v_enter_action.get()
        c["auto_check_on_sentence_end"] = bool(self.v_auto_sent.get())
        c["auto_commit_when_no_issues"] = bool(self.v_auto_commit.get())
        c["mock_mode_when_no_key"] = bool(self.v_mock.get())
        c["commit_method"] = self.v_commit_method.get()
        c["excluded_processes"] = [x.strip() for x in self.v_excl.get().split(",") if x.strip()]
        return c

    def _run_test(self, cfg_obj: Dict[str, Any], task: str, profile_override=None, effort_override=None) -> None:
        t = THEMES.get(self.v_theme.get(), THEMES["dark"])
        self.status_lbl.config(text="正在测试连接…", fg=t["yellow"])

        def worker():
            try:
                res = call_ai("我今天在次检查一下这个功能。", cfg_obj, task=task, profile_override=profile_override, effort_override=effort_override)
                lbl = f"成功：{res['model_label']}，检出 {len(res['issues'])} 条建议"
                color = t["green"]
            except Exception as e:
                lbl = f"失败：{e}"
                color = t["red"]
            self.after(0, lambda: self.winfo_exists() and self.status_lbl.config(text=lbl[:105], fg=color))

        threading.Thread(target=worker, daemon=True).start()

    def _test_task(self, task: str) -> None:
        self._run_test(self._build_cfg(), task)

    def _test_current_model(self) -> None:
        prof = self._read_editor_into_dict("test")
        self._run_test(self._build_cfg(), "check", profile_override=prof, effort_override=prof.get("default_reasoning", "default"))

    def _open_json(self) -> None:
        try:
            os.startfile(CONFIG_PATH)
        except Exception as e:
            messagebox.showerror("打开失败", str(e), parent=self)

    def _cancel(self) -> None:
        # Revert theme preview if cancelled
        if self.on_preview_theme:
            self.on_preview_theme(None)
        self.destroy()

    def _save(self) -> None:
        new_cfg = self._build_cfg()
        save_config(new_cfg)
        self.on_save(new_cfg)
        self.destroy()


# ---------------------------------------------------------------------------
# Main Application Controller & Floating UI
# ---------------------------------------------------------------------------
class AIBufferApp:
    def __init__(self) -> None:
        self.cfg = load_config()
        self.cfg_mtime = os.path.getmtime(CONFIG_PATH) if os.path.exists(CONFIG_PATH) else 0.0
        self.event_q: "queue.Queue[Dict[str, Any]]" = queue.Queue()

        self.buffer_text: str = ""
        self.live_preedit: str = ""
        self.live_cands: List[Dict[str, str]] = []
        self.live_sel: int = 0
        self.live_page: int = 0
        self.live_has_next: bool = False
        self.target_hwnd: int = 0
        self.target_focus_hwnd: int = 0
        self.target_proc_name: str = ""
        self.last_state_written: str = ""
        self.ai_busy: bool = False
        self.ai_gen: int = 0
        self.ai_error: str = ""
        self.ai_has_result: bool = False
        self.checked_prefix_len: int = 0
        self.last_checked_text: str = ""
        self._in_flight_text: str = ""
        self._recheck_pending: bool = False
        self._auto_check_timer: Optional[str] = None
        self.draft_editing: bool = False
        self._edit_entered_at: float = 0.0
        self._pinned_pos: Optional[Tuple[int, int]] = None
        self._last_caret_pos: Optional[Tuple[int, int]] = None
        self._last_placed_xy: Optional[Tuple[int, int]] = None
        self._session_anchor_rc: Optional[Tuple[int, int, int, int]] = None
        self._session_anchor_x: Optional[int] = None
        self._session_anchor_y: Optional[int] = None
        self._session_above: bool = False
        self._session_caret_mtime: float = 0.0
        self._session_started_at: float = 0.0
        self._last_placed_h: int = 0
        self._target_switched_wall: float = 0.0
        self._draft_visible: bool = False
        self._last_draft_render_sig: str = ""
        self._suppress_draft_sync: bool = False
        self._drag_press_screen: Optional[Tuple[int, int]] = None
        self._applied_theme: str = self.cfg.get("theme", "dark")

        # Review state
        self.mode: str = "idle"  # idle | draft | checking | review | edit | toast
        self.review_base_text: str = ""
        self.issues: List[Dict[str, Any]] = []
        self.issue_idx: int = 0
        self.polished_text: str = ""
        self.show_polish: bool = False
        self.model_label: str = ""
        self.toast_text: str = ""
        self.settings_win: Optional[SettingsDialog] = None
        self._drag_origin: Optional[Tuple[int, int]] = None

        self.root = tk.Tk()
        self.root.withdraw()

        # Draft floating bar (non-activating, sits cleanly while typing)
        self.draft_win = tk.Toplevel(self.root)
        self.draft_win.overrideredirect(True)
        self.draft_win.attributes("-topmost", True)
        self.draft_win.attributes("-alpha", 0.96)
        self.draft_win.configure(bg="#1E2028")
        self._build_draft_ui()
        self.draft_win.withdraw()

        # Review card (activates for smooth keyboard confirmation Y/N/A/P/E/Esc)
        self.review_win = tk.Toplevel(self.root)
        self.review_win.overrideredirect(True)
        self.review_win.attributes("-topmost", True)
        self.review_win.attributes("-alpha", 0.98)
        self.review_win.configure(bg="#1E2028")
        self._build_review_ui()
        self.review_win.withdraw()

        self.own_hwnds = set()

        self.watcher = QueueWatcher(self.event_q)
        self.watcher.start()

        self._write_state_file(force=True)
        log_msg("AI Buffer Daemon started")

        # Pre-warm TLS keep-alive connection to the active check model
        try:
            _p = resolve_provider(self.cfg, "check")
            if _p.get("api_base") and (_p.get("resolved_api_key") or _p.get("is_local")):
                _HTTP_POOL.prewarm(_p["api_base"])
        except Exception:
            pass

        # Also support opening settings directly via --settings flag
        if "--settings" in sys.argv:
            self.root.after(150, self.open_settings)

        self.root.after(25, self._tick)
        self.root.after(120, self._poll_foreground_and_config)

    # ---------------- UI Construction ----------------
    def _build_draft_ui(self) -> None:
        t = get_theme(self.cfg)
        self.draft_outer = tk.Frame(self.draft_win, bg=t["border"], padx=1, pady=1)
        self.draft_outer.pack(fill="both", expand=True)
        self.draft_body = tk.Frame(self.draft_outer, bg=t["bg"], padx=10, pady=7)
        self.draft_body.pack(fill="both", expand=True)

        self.draft_top = tk.Frame(self.draft_body, bg=t["bg"])
        self.draft_top.pack(fill="x")
        self.draft_badge = tk.Label(
            self.draft_top, text="● AI 缓冲", bg=t["bg"], fg=t["accent"], font=("Microsoft YaHei UI", 8, "bold"), cursor="fleur"
        )
        self.draft_badge.pack(side="left")
        self.draft_badge.bind("<ButtonPress-1>", self._start_drag)
        self.draft_badge.bind("<B1-Motion>", self._do_drag)
        self.draft_badge.bind("<Double-Button-1>", self._reset_follow_caret)

        self.draft_count = tk.Label(self.draft_top, text="0 字", bg=t["bg"], fg=t["muted"], font=("Microsoft YaHei UI", 8))
        self.draft_count.pack(side="left", padx=(6, 0))

        self.ai_status_lbl = tk.Label(
            self.draft_top, text="· AI 校对就绪", bg=t["bg"], fg=t["muted"], font=("Microsoft YaHei UI", 8), anchor="w"
        )
        self.ai_status_lbl.pack(side="left", padx=(6, 0))

        self.ai_model_lbl = tk.Label(
            self.draft_top, text="", bg=t["bg"], fg=t["hint"], font=("Microsoft YaHei UI", 7), anchor="w"
        )
        self.ai_model_lbl.pack(side="left", padx=(6, 0))

        self.draft_btns_frame = tk.Frame(self.draft_top, bg=t["bg"])
        self.draft_btns_frame.pack(side="right")

        def mk_btn(text: str, bg: str, fg: str, cmd) -> tk.Button:
            return tk.Button(
                self.draft_btns_frame, text=text, bg=bg, fg=fg, relief="flat", padx=6, pady=1, font=("Microsoft YaHei UI", 8), cursor="hand2", command=cmd
            )

        self.db_edit = mk_btn("编辑", t["btn_bg"], t["yellow"], lambda: self.enter_draft_edit())
        self.db_edit.pack(side="left", padx=2)
        self.db_check = mk_btn("查错", t["accent"], t["accent_fg"], lambda: self.trigger_ai("check"))
        self.db_check.pack(side="left", padx=2)
        self.db_polish = mk_btn("润色", t["green"], t["green_fg"], lambda: self.trigger_ai("polish"))
        self.db_polish.pack(side="left", padx=2)
        self.db_commit = mk_btn("上屏", t["btn_bg"], t["btn_fg"], self.commit_raw_now)
        self.db_commit.pack(side="left", padx=2)
        self.db_clear = mk_btn("清空", t["btn_bg"], t["red"], self.clear_buffer)
        self.db_clear.pack(side="left", padx=2)
        self.db_set = mk_btn("⚙", t["btn_bg"], t["accent"], self.open_settings)
        self.db_set.pack(side="left", padx=(2, 0))

        # Editable buffer text box (click anywhere inside to place cursor & edit)
        self.draft_text = tk.Text(
            self.draft_body,
            height=1,
            width=54,
            bg=t["card_bg"],
            fg=t["fg"],
            insertbackground=t["green"],
            selectbackground=t["select_bg"],
            selectforeground=t["select_fg"],
            relief="flat",
            wrap="char",
            font=("Microsoft YaHei UI", 10),
            padx=6,
            pady=4,
            borderwidth=0,
            undo=True,
        )
        self.draft_text.pack(fill="x", pady=(5, 0))
        self.draft_text.bind("<ButtonPress-1>", self._on_draft_text_click)
        self.draft_text.bind("<KeyRelease>", self._on_draft_text_change)
        self.draft_text.bind("<Return>", self._on_draft_enter)
        self.draft_text.bind("<KP_Enter>", self._on_draft_enter)
        self.draft_text.bind("<Escape>", self._on_draft_escape)
        self.draft_text.bind("<Control-Return>", self._on_draft_ctrl_enter)
        self.draft_text.bind("<Control-KP_Enter>", self._on_draft_ctrl_enter)
        self.draft_text.bind("<FocusOut>", self._on_draft_focus_out)
        self.draft_text.tag_configure("preedit", foreground=t["accent"], underline=True)
        self._configure_diff_tags(t)

        # Fixed-height permanent candidate bar: NEVER packs/unpacks between candidate & non-candidate states (0px jump!)
        try:
            dpi = int(user32.GetDpiForSystem())
        except Exception:
            dpi = 96
        cand_h = max(36, int(36 * dpi / 96))
        self.cand_frame = tk.Frame(self.draft_body, bg=t["bg"], height=cand_h)
        self.cand_frame.pack_propagate(False)
        self.cand_frame.pack(fill="x", pady=(4, 0))
        self.cand_items: List[Tuple[tk.Frame, tk.Label, tk.Label, tk.Label]] = []
        for idx in range(9):
            pill = tk.Frame(self.cand_frame, bg=t["bg"], padx=7, pady=2, cursor="hand2")
            lbl_num = tk.Label(pill, text="", bg=t["bg"], fg=t["muted"], font=("Microsoft YaHei UI", 10), cursor="hand2")
            lbl_num.pack(side="left")
            lbl_txt = tk.Label(pill, text="", bg=t["bg"], fg=t["fg"], font=("Microsoft YaHei UI", 11), cursor="hand2")
            lbl_txt.pack(side="left")
            lbl_cmt = tk.Label(pill, text="", bg=t["bg"], fg=t["muted"], font=("Microsoft YaHei UI", 9), cursor="hand2")
            lbl_cmt.pack(side="left", padx=(3, 0))
            for w in (pill, lbl_num, lbl_txt, lbl_cmt):
                w.bind("<ButtonPress-1>", lambda _e, i=idx: self._click_candidate(i))
                w.bind("<MouseWheel>", self._on_cand_wheel)
            self.cand_items.append((pill, lbl_num, lbl_txt, lbl_cmt))

        self.cand_pager = tk.Frame(self.cand_frame, bg=t["bg"])
        self.cand_prev_btn = tk.Label(
            self.cand_pager, text="‹", bg=t["btn_bg"], fg=t["muted"], font=("Microsoft YaHei UI", 10, "bold"), padx=6, pady=1, cursor="hand2"
        )
        self.cand_prev_btn.pack(side="left", padx=(4, 2))
        self.cand_prev_btn.bind("<ButtonPress-1>", lambda _e: self._page_candidates(-1))
        self.cand_page_lbl = tk.Label(self.cand_pager, text="", bg=t["bg"], fg=t["muted"], font=("Microsoft YaHei UI", 8))
        self.cand_page_lbl.pack(side="left", padx=2)
        self.cand_next_btn = tk.Label(
            self.cand_pager, text="›", bg=t["btn_bg"], fg=t["muted"], font=("Microsoft YaHei UI", 10, "bold"), padx=6, pady=1, cursor="hand2"
        )
        self.cand_next_btn.pack(side="left", padx=(2, 0))
        self.cand_next_btn.bind("<ButtonPress-1>", lambda _e: self._page_candidates(1))
        self.cand_frame.bind("<MouseWheel>", self._on_cand_wheel)

    def _build_review_ui(self) -> None:
        t = get_theme(self.cfg)
        self.rev_outer = tk.Frame(self.review_win, bg=t["border_review"], padx=1, pady=1)
        self.rev_outer.pack(fill="both", expand=True)
        self.rev_body = tk.Frame(self.rev_outer, bg=t["bg_alt"], padx=14, pady=11)
        self.rev_body.pack(fill="both", expand=True)

        # Header
        self.rev_hdr = tk.Frame(self.rev_body, bg=t["bg_alt"])
        self.rev_hdr.pack(fill="x")
        self.rev_title = tk.Label(
            self.rev_hdr, text="AI 校对", bg=t["bg_alt"], fg=t["accent"], font=("Microsoft YaHei UI", 9, "bold"), cursor="fleur"
        )
        self.rev_title.pack(side="left")
        self.rev_title.bind("<ButtonPress-1>", self._start_drag_rev)
        self.rev_title.bind("<B1-Motion>", self._do_drag_rev)

        self.rev_model = tk.Label(self.rev_hdr, text="", bg=t["bg_alt"], fg=t["hint"], font=("Microsoft YaHei UI", 8))
        self.rev_model.pack(side="left", padx=8)

        self.rev_set_btn = tk.Button(
            self.rev_hdr, text="⚙", bg=t["btn_bg"], fg=t["accent"], relief="flat", padx=6, pady=0, font=("Microsoft YaHei UI", 8), command=self.open_settings
        )
        self.rev_set_btn.pack(side="right")

        # Highlighted text preview
        self.rev_text = tk.Text(
            self.rev_body,
            height=3,
            width=58,
            bg=t["card_bg"],
            fg=t["fg"],
            insertbackground=t["fg"],
            relief="flat",
            wrap="char",
            font=("Microsoft YaHei UI", 11),
            padx=8,
            pady=6,
            borderwidth=0,
        )
        self.rev_text.pack(fill="x", pady=(8, 6))
        self.rev_text.tag_configure("cur_issue", background=t["cur_issue_bg"], foreground=t["cur_issue_fg"], underline=True)
        self.rev_text.tag_configure("other_issue", background=t["other_issue_bg"], foreground=t["other_issue_fg"])
        self.rev_text.tag_configure("accepted", background=t["accepted_bg"], foreground=t["accepted_fg"])
        self.rev_text.tag_configure("polish_hl", foreground=t["green"])

        # Current issue detail card
        self.issue_card = tk.Frame(self.rev_body, bg=t["card_bg"], padx=10, pady=7)
        self.issue_card.pack(fill="x", pady=(0, 8))

        self.issue_head = tk.Label(
            self.issue_card, text="", bg=t["card_bg"], fg=t["yellow"], font=("Microsoft YaHei UI", 9, "bold"), anchor="w"
        )
        self.issue_head.pack(fill="x")
        self.issue_diff = tk.Label(
            self.issue_card, text="", bg=t["card_bg"], fg=t["fg_strong"], font=("Microsoft YaHei UI", 11, "bold"), anchor="w"
        )
        self.issue_diff.pack(fill="x", pady=(2, 1))
        self.issue_reason = tk.Label(
            self.issue_card, text="", bg=t["card_bg"], fg=t["muted"], font=("Microsoft YaHei UI", 9), anchor="w", wraplength=490, justify="left"
        )
        self.issue_reason.pack(fill="x")

        # Action bar
        self.rev_bar = tk.Frame(self.rev_body, bg=t["bg_alt"])
        self.rev_bar.pack(fill="x")

        def rbtn(text: str, bg: str, fg: str, cmd) -> tk.Button:
            return tk.Button(
                self.rev_bar, text=text, bg=bg, fg=fg, relief="flat", padx=8, pady=4, font=("Microsoft YaHei UI", 8, "bold"), cursor="hand2", command=cmd
            )

        self.btn_accept = rbtn("采纳 (Enter/Y)", t["green"], t["green_fg"], self.accept_current)
        self.btn_accept.pack(side="left", padx=(0, 4))
        self.btn_skip = rbtn("跳过 (Tab/N)", t["skip_bg"], t["btn_fg"], self.skip_current)
        self.btn_skip.pack(side="left", padx=4)
        self.btn_all = rbtn("全采纳并提交 (A)", t["accent"], t["accent_fg"], self.accept_all_and_commit)
        self.btn_all.pack(side="left", padx=4)
        self.btn_polish = rbtn("润色 (P/R)", t["btn_bg"], t["green"], self.toggle_polish)
        self.btn_polish.pack(side="left", padx=4)
        self.btn_edit = rbtn("编辑 (E)", t["btn_bg"], t["yellow"], self.enter_edit_mode)
        self.btn_edit.pack(side="left", padx=4)
        self.btn_raw = rbtn("直出 (S)", t["btn_bg"], t["red"], self.commit_raw_from_review)
        self.btn_raw.pack(side="right")

        self.rev_hint = tk.Label(
            self.rev_body,
            text="快捷键：Enter/Y 采纳 · Tab/N 跳过 · ←/→ 切换 · A 全部采纳 · P 切润色 · R 重新润色 · E 手改 · S 原文直出 · Esc 返回",
            bg=t["bg_alt"],
            fg=t["hint"],
            font=("Microsoft YaHei UI", 7),
            anchor="w",
        )
        self.rev_hint.pack(fill="x", pady=(6, 0))

        self.review_win.bind("<KeyPress>", self._on_review_key)

    def _configure_diff_tags(self, t: Dict[str, str]) -> None:
        theme = self.cfg.get("theme", "dark")
        is_light = (theme == "light")
        is_black = (theme == "black")

        if is_light:
            arrow_fg = "#EA580C"
            del_bg_pend, del_fg_pend = "#FEE2E2", "#B91C1C"
            del_bg_cur, del_fg_cur = "#DC2626", "#FFFFFF"
            add_fg_pend = "#15803D"
            add_bg_cur, add_fg_cur = "#16A34A", "#FFFFFF"
            acc_fg = "#15803D"
        elif is_black:
            arrow_fg = "#FACC15"
            del_bg_pend, del_fg_pend = "#36171C", "#C97A84"
            del_bg_cur, del_fg_cur = "#DC2626", "#FFFFFF"
            add_fg_pend = "#5FA36C"
            add_bg_cur, add_fg_cur = "#4ADE80", "#051B0C"
            acc_fg = t["green"]
        else:  # dark
            arrow_fg = "#FBBF24"
            del_bg_pend, del_fg_pend = "#43242B", "#D68896"
            del_bg_cur, del_fg_cur = "#C93B4E", "#FFFFFF"
            add_fg_pend = "#74A863"
            add_bg_cur, add_fg_cur = "#22C55E", "#091A0F"
            acc_fg = t["green"]

        self.draft_text.tag_configure("cur_arrow", foreground=arrow_fg, font=("Microsoft YaHei UI", 10, "bold"))
        self.draft_text.tag_configure(
            "del_pend", background=del_bg_pend, foreground=del_fg_pend, overstrike=True, font=("Microsoft YaHei UI", 10)
        )
        self.draft_text.tag_configure(
            "del_cur", background=del_bg_cur, foreground=del_fg_cur, overstrike=True, font=("Microsoft YaHei UI", 10, "bold")
        )
        self.draft_text.tag_configure("add_pend", background="", foreground=add_fg_pend, font=("Microsoft YaHei UI", 10))
        self.draft_text.tag_configure(
            "add_cur", background=add_bg_cur, foreground=add_fg_cur, font=("Microsoft YaHei UI", 10, "bold")
        )
        self.draft_text.tag_configure("accepted", foreground=acc_fg)

    def apply_theme(self, theme_key: Optional[str] = None) -> None:
        key = theme_key or self.cfg.get("theme", "dark")
        t = THEMES.get(key, THEMES["dark"])
        # Draft window
        self.draft_win.configure(bg=t["bg"])
        self.draft_outer.config(bg=t["border_edit"] if self.draft_editing else t["border"])
        self.draft_body.config(bg=t["bg"])
        self.draft_top.config(bg=t["bg"])
        self.draft_badge.config(bg=t["bg"], fg=t["green"] if self.draft_editing else (t["yellow"] if self.ai_busy else t["accent"]))
        self.draft_count.config(bg=t["bg"], fg=t["muted"])
        self.draft_btns_frame.config(bg=t["bg"])
        self.db_edit.config(bg=t["btn_bg"], fg=t["yellow"])
        self.db_check.config(bg=t["accent"], fg=t["accent_fg"])
        self.db_polish.config(bg=t["green"], fg=t["green_fg"])
        self.db_commit.config(bg=t["btn_bg"], fg=t["btn_fg"])
        self.db_clear.config(bg=t["btn_bg"], fg=t["red"])
        self.db_set.config(bg=t["btn_bg"], fg=t["accent"])
        self.draft_text.config(
            bg=t["card_bg"], fg=t["fg"], insertbackground=t["green"], selectbackground=t["select_bg"], selectforeground=t["select_fg"]
        )
        self.draft_text.tag_configure("preedit", foreground=t["accent"], underline=True)
        self._configure_diff_tags(t)
        self.cand_frame.config(bg=t["bg"])
        self._sync_cand_strip()
        self.ai_status_lbl.config(bg=t["bg"])
        self.ai_model_lbl.config(bg=t["bg"], fg=t["hint"])
        self._render_inline_ai_pane()

        # Review window
        self.review_win.configure(bg=t["bg_alt"])
        self.rev_outer.config(bg=t["border_review"])
        self.rev_body.config(bg=t["bg_alt"])
        self.rev_hdr.config(bg=t["bg_alt"])
        self.rev_title.config(bg=t["bg_alt"], fg=t["accent"])
        self.rev_model.config(bg=t["bg_alt"], fg=t["hint"])
        self.rev_set_btn.config(bg=t["btn_bg"], fg=t["accent"])
        self.rev_text.config(bg=t["card_bg"], fg=t["fg"], insertbackground=t["fg"])
        self.rev_text.tag_configure("cur_issue", background=t["cur_issue_bg"], foreground=t["cur_issue_fg"], underline=True)
        self.rev_text.tag_configure("other_issue", background=t["other_issue_bg"], foreground=t["other_issue_fg"])
        self.rev_text.tag_configure("accepted", background=t["accepted_bg"], foreground=t["accepted_fg"])
        self.rev_text.tag_configure("polish_hl", foreground=t["green"])
        self.issue_card.config(bg=t["card_bg"])
        self.issue_head.config(bg=t["card_bg"], fg=t["yellow"])
        self.issue_diff.config(bg=t["card_bg"], fg=t["fg_strong"])
        self.issue_reason.config(bg=t["card_bg"], fg=t["muted"])
        self.rev_bar.config(bg=t["bg_alt"])
        self.btn_accept.config(bg=t["green"], fg=t["green_fg"])
        self.btn_skip.config(bg=t["skip_bg"], fg=t["btn_fg"])
        self.btn_all.config(bg=t["accent"], fg=t["accent_fg"])
        self.btn_polish.config(bg=t["btn_bg"], fg=t["green"])
        self.btn_edit.config(bg=t["btn_bg"], fg=t["yellow"])
        self.btn_raw.config(bg=t["btn_bg"], fg=t["red"])
        self.rev_hint.config(bg=t["bg_alt"], fg=t["hint"])

    # ---------------- Positioning & Dragging (Tight Caret Follow, Zero Candidate-Toggle Jitter) ----------------
    def _reset_session_anchor(self) -> None:
        self._session_anchor_rc = None
        self._session_anchor_x = None
        self._session_anchor_y = None
        self._session_above = False
        self._last_placed_xy = None

    def _reset_follow_caret(self, _event=None) -> None:
        self._pinned_pos = None
        self._reset_session_anchor()
        self._position_window(self.draft_win, force=True)

    def _check_fresh_caret_snap(self) -> None:
        """Snaps tightly to a newly reported TSF caret when WeaselServer updates ai_buffer_caret.txt
        (e.g. ~10ms after the first keystroke in a new input box or new line), without jittering on small shifts."""
        if not self._draft_visible or self.draft_editing or self._pinned_pos is not None:
            return
        if not self.cfg.get("follow_caret", True):
            return
        try:
            if not os.path.exists(CARET_PATH):
                return
            mt = os.path.getmtime(CARET_PATH)
            if mt <= self._session_caret_mtime:
                return
            self._session_caret_mtime = mt
            rc = _read_weasel_server_caret()
            if rc is None:
                return
            al, at, ar, ab = rc
            if self._session_anchor_rc is None:
                self._position_window(self.draft_win, force=True)
                return
            pal, pat, _, _ = self._session_anchor_rc
            # Within 0.4s of starting a new typing session, snap to any genuine caret shift (>8px);
            # mid-sentence, only re-anchor if user clicked a totally different box/line (>80px / >30px).
            early = (time.monotonic() - self._session_started_at) < 0.40
            dx_thr, dy_thr = (8, 8) if early else (80, 30)
            if abs(al - pal) > dx_thr or abs(at - pat) > dy_thr:
                self._reset_session_anchor()
                self._position_window(self.draft_win, force=True)
        except Exception:
            pass

    def _position_window(self, win: tk.Toplevel, force: bool = False) -> None:
        # Once draft_win has a locked session position, don't move it during candidate/non-candidate switches
        if win is self.draft_win and not force and self._session_anchor_x is not None and self._session_anchor_y is not None:
            return

        win.update_idletasks()
        w = max(win.winfo_reqwidth(), 240)
        h = max(win.winfo_reqheight(), 60)

        target_xy: Optional[Tuple[int, int]] = None

        if self._pinned_pos is not None:
            px, py = self._pinned_pos
            ml, mt, mr, mb = get_monitor_work_area(px, py)
            target_xy = (max(ml + 4, min(mr - w - 4, px)), max(mt + 4, min(mb - h - 4, py)))
        elif self.cfg.get("follow_caret", True):
            min_mt = (self._target_switched_wall - 0.15) if self._target_switched_wall > 0.0 else 0.0
            anchor = get_caret_anchor_rect(self.target_hwnd, min_caret_mtime=min_mt)
            if anchor is not None:
                al, at, ar, ab, weasel_vis = anchor
                ml, mt, mr, mb = get_monitor_work_area(al, at)
                gap = 6
                # No bottom AI pane -> no extra headroom gap! Hug the caret tightly (6px).
                place_above = bool(weasel_vis) or ((ab + gap + h) > (mb - 4))
                if place_above and (at - gap - h) < (mt + 4):
                    place_above = False
                ax = max(ml + 6, min(mr - w - 6, al))
                if place_above:
                    ay = max(mt + 4, at - h - gap)
                else:
                    ay = min(mb - h - 4, ab + gap)
                    ay = max(mt + 4, ay)
                if win is self.draft_win:
                    self._session_anchor_rc = (al, at, ar, ab)
                    self._session_anchor_x = ax
                    self._session_anchor_y = ay
                    self._session_above = place_above
                    self._last_placed_h = h
                    try:
                        if os.path.exists(CARET_PATH):
                            self._session_caret_mtime = os.path.getmtime(CARET_PATH)
                    except Exception:
                        pass
                self._last_caret_pos = (ax, ay)
                target_xy = (ax, ay)

        if target_xy is None:
            sw, sh = win.winfo_screenwidth(), win.winfo_screenheight()
            ml, mt, mr, mb = get_monitor_work_area(sw // 2, sh // 2)
            if self._last_caret_pos:
                lx, ly = self._last_caret_pos
                target_xy = (max(ml + 6, min(mr - w - 6, lx)), max(mt + 4, min(mb - h - 4, ly)))
            else:
                target_xy = (mr - w - 32, mb - h - 48)
            if win is self.draft_win:
                self._session_anchor_x, self._session_anchor_y = target_xy

        tx, ty = target_xy
        if force or win is not self.draft_win or self._last_placed_xy != target_xy:
            if win is self.draft_win:
                self._last_placed_xy = target_xy
            move_window_no_activate(win, tx, ty)

    def _place_bottom_right(self, win: tk.Toplevel) -> None:
        self._position_window(win, force=True)

    def _start_drag(self, event) -> None:
        self._drag_press_screen = (event.x_root, event.y_root)
        self._drag_origin = (event.x_root - self.draft_win.winfo_x(), event.y_root - self.draft_win.winfo_y())

    def _do_drag(self, event) -> None:
        if self._drag_origin and self._drag_press_screen:
            if abs(event.x_root - self._drag_press_screen[0]) + abs(event.y_root - self._drag_press_screen[1]) < 8:
                return
            x = event.x_root - self._drag_origin[0]
            y = event.y_root - self._drag_origin[1]
            self._pinned_pos = (x, y)
            self._last_placed_xy = (x, y)
            move_window_no_activate(self.draft_win, x, y)

    def _start_drag_rev(self, event) -> None:
        self._drag_press_screen = (event.x_root, event.y_root)
        self._drag_origin = (event.x_root - self.review_win.winfo_x(), event.y_root - self.review_win.winfo_y())

    def _do_drag_rev(self, event) -> None:
        if self._drag_origin and self._drag_press_screen:
            if abs(event.x_root - self._drag_press_screen[0]) + abs(event.y_root - self._drag_press_screen[1]) < 8:
                return
            x = event.x_root - self._drag_origin[0]
            y = event.y_root - self._drag_origin[1]
            self._pinned_pos = (x, y)
            move_window_no_activate(self.review_win, x, y)

    # ---------------- Editable Buffer Interactions ----------------
    def _sync_draft_text_widget(self, text: str, preedit: str = "") -> None:
        self._suppress_draft_sync = True
        try:
            self.draft_text.delete("1.0", "end")
            rendered_len_text = text
            cur_pos_idx: Optional[str] = None
            if text:
                if not self.draft_editing and self.issues:
                    cursor = 0
                    extra_chars = 0
                    for idx, iss in enumerate(self.issues):
                        s, e = iss["start"], iss["end"]
                        if s < cursor or e > len(text):
                            continue
                        dec = iss.get("decision", "pending")
                        if dec == "pending" and text[s:e] != iss["original"]:
                            continue
                        if s > cursor:
                            self.draft_text.insert("end", text[cursor:s])
                        if dec == "pending":
                            is_cur = (idx == self.issue_idx)
                            orig = iss["original"]
                            sugg = iss["suggestion"]
                            if is_cur:
                                cur_pos_idx = self.draft_text.index("end-1c")
                                self.draft_text.insert("end", "▸", "cur_arrow")
                                extra_chars += 1
                            if orig:
                                self.draft_text.insert("end", orig, "del_cur" if is_cur else "del_pend")
                            if sugg:
                                self.draft_text.insert("end", sugg, "add_cur" if is_cur else "add_pend")
                                extra_chars += len(sugg)
                        elif dec == "accept":
                            self.draft_text.insert("end", text[s:e], "accepted")
                        else:
                            # Kept original
                            self.draft_text.insert("end", text[s:e])
                        cursor = e
                    if cursor < len(text):
                        self.draft_text.insert("end", text[cursor:])
                    rendered_len_text = text + ("字" * extra_chars)
                else:
                    self.draft_text.insert("end", text)
            if preedit:
                self.draft_text.insert("end", preedit, "preedit")
                rendered_len_text += preedit
            lines = rendered_len_text.splitlines() or [""]
            est_lines = 0
            for ln in lines:
                w = sum(2 if ord(ch) > 127 else 1 for ch in ln)
                est_lines += max(1, (w + 45) // 46)
            self.draft_text.config(height=max(1, min(6, est_lines)))
            if cur_pos_idx:
                self.draft_text.see(cur_pos_idx)
        finally:
            self._suppress_draft_sync = False

    def _click_candidate(self, idx: int) -> None:
        """Select candidate 1..9 by sending its digit key back to the target window (non-activating)."""
        if idx < 0 or idx >= len(self.live_cands):
            return
        vk = 0x31 + idx  # '1'..'9'
        hwnd = self.target_hwnd
        def _send():
            if hwnd and user32.GetForegroundWindow() != hwnd:
                focus_window(hwnd, self.target_focus_hwnd)
                time.sleep(0.015)
            send_vk(vk)
        threading.Thread(target=_send, daemon=True).start()

    def _page_candidates(self, delta: int) -> None:
        vk = VK_PRIOR if delta < 0 else VK_NEXT
        hwnd = self.target_hwnd
        def _send():
            if hwnd and user32.GetForegroundWindow() != hwnd:
                focus_window(hwnd, self.target_focus_hwnd)
                time.sleep(0.015)
            send_vk(vk)
        threading.Thread(target=_send, daemon=True).start()

    def _on_cand_wheel(self, event) -> None:
        if not self.live_cands:
            return
        self._page_candidates(-1 if event.delta > 0 else 1)

    def _sync_cand_strip(self) -> None:
        """Updates pills inside the permanent fixed-height candidate row (never packs/unpacks cand_frame)."""
        t = get_theme(self.cfg)
        self.cand_frame.config(bg=t["bg"])
        for pill, _, _, _ in self.cand_items:
            pill.pack_forget()
        self.cand_pager.pack_forget()

        if not self.live_cands or self.draft_editing:
            return

        for idx, item in enumerate(self.live_cands[:9]):
            pill, lbl_num, lbl_txt, lbl_cmt = self.cand_items[idx]
            if isinstance(item, dict):
                ctext = str(item.get("t") or "")
                ccomment = str(item.get("c") or "")
            else:
                ctext, ccomment = str(item), ""
            is_sel = (idx == self.live_sel)
            p_bg = t["accent"] if is_sel else t["bg"]
            num_fg = t["accent_fg"] if is_sel else t["muted"]
            txt_fg = t["accent_fg"] if is_sel else t["fg_strong"]
            cmt_fg = t["accent_fg"] if is_sel else t["muted"]

            pill.config(bg=p_bg)
            lbl_num.config(text=f"{idx + 1}. ", bg=p_bg, fg=num_fg)
            lbl_txt.config(text=ctext, bg=p_bg, fg=txt_fg, font=("Microsoft YaHei UI", 11, "bold" if is_sel else "normal"))
            if ccomment:
                lbl_cmt.config(text=ccomment, bg=p_bg, fg=cmt_fg)
                if not lbl_cmt.winfo_ismapped():
                    lbl_cmt.pack(side="left", padx=(3, 0))
            else:
                if lbl_cmt.winfo_ismapped():
                    lbl_cmt.pack_forget()
            pill.pack(side="left", padx=(0, 4))

        if self.live_page > 0 or self.live_has_next:
            self.cand_pager.config(bg=t["bg"])
            self.cand_prev_btn.config(bg=t["btn_bg"], fg=t["fg"] if self.live_page > 0 else t["hint"])
            self.cand_next_btn.config(bg=t["btn_bg"], fg=t["fg"] if self.live_has_next else t["hint"])
            self.cand_page_lbl.config(text=f"P{self.live_page + 1}", bg=t["bg"], fg=t["muted"])
            self.cand_pager.pack(side="right", padx=(6, 0))

    def _capture_target_before_focus(self) -> None:
        fg = user32.GetForegroundWindow()
        if not fg:
            return
        own = {get_tk_hwnd(self.draft_win), get_tk_hwnd(self.review_win)}
        if self.settings_win and self.settings_win.winfo_exists():
            own.add(get_tk_hwnd(self.settings_win))
        if fg not in own:
            _, pname = get_hwnd_process_info(fg)
            if pname.lower() not in ("pythonw.exe", "python.exe"):
                self.target_hwnd = fg
                self.target_proc_name = pname
                fchild = get_focused_child_hwnd(fg)
                if fchild:
                    self.target_focus_hwnd = fchild

    def enter_draft_edit(self, click_index: Optional[str] = None) -> None:
        if not self.buffer_text and self.mode not in ("draft", "checking"):
            return
        self._capture_target_before_focus()
        self.draft_editing = True
        self._edit_entered_at = time.monotonic()
        self._sync_draft_text_widget(self.buffer_text, "")  # clean editable text without inline diff tags
        self._write_state_file(force=True)  # pass=1 so Rime types straight into buffer box!
        t = get_theme(self.cfg)
        self.draft_outer.config(bg=t["border_edit"])
        self.draft_badge.config(text="● 编辑缓冲", fg=t["green"])
        self.ai_status_lbl.config(text="· Rime 直入，Esc 返回", fg=t["green"])
        set_activatable_style(self.draft_win)
        self.draft_win.deiconify()
        self.draft_win.lift()
        self.draft_win.focus_force()
        self.draft_text.focus_set()
        if click_index:
            try:
                self.draft_text.mark_set("insert", click_index)
            except Exception:
                self.draft_text.mark_set("insert", "end")
        else:
            self.draft_text.mark_set("insert", "end")

    def exit_draft_edit(self, restore_target: bool = False, sync_text: bool = True) -> None:
        if not self.draft_editing:
            return
        if sync_text:
            self.buffer_text = self.draft_text.get("1.0", "end-1c")
        self.draft_editing = False
        t = get_theme(self.cfg)
        self.draft_outer.config(bg=t["border"])
        self.draft_badge.config(
            text="● 缓冲中",
            fg=t["accent"],
        )
        self.draft_count.config(text=f"{len(self.buffer_text)} 字")
        self._render_inline_ai_pane()
        set_no_activate_style(self.draft_win)
        self._write_state_file(force=True)
        if restore_target and self.target_hwnd:
            focus_window(self.target_hwnd, self.target_focus_hwnd)

    def _on_draft_text_click(self, event) -> str:
        click_idx = f"@{event.x},{event.y}"
        if not self.draft_editing:
            self.enter_draft_edit(click_index=click_idx)
            self.root.after(20, lambda: self.draft_text.mark_set("insert", click_idx))
            return "break"
        return ""

    def _on_draft_text_change(self, _event=None) -> None:
        if self._suppress_draft_sync or not self.draft_editing:
            return
        new_txt = self.draft_text.get("1.0", "end-1c")
        if new_txt != self.buffer_text:
            self.buffer_text = new_txt
            self.draft_count.config(text=f"{len(self.buffer_text)} 字")
            lines = new_txt.splitlines() or [""]
            est_lines = sum(max(1, (sum(2 if ord(ch) > 127 else 1 for ch in ln) + 45) // 46) for ln in lines)
            self.draft_text.config(height=max(1, min(4, est_lines)))

    def _on_draft_enter(self, event) -> str:
        shift = bool(event.state & 0x1)
        ctrl = bool(event.state & 0x4)
        if shift:
            self.draft_text.insert("insert", "\n")
            self._on_draft_text_change()
            return "break"
        if ctrl:
            self.exit_draft_edit(restore_target=False)
            self.trigger_ai("check")
            return "break"
        self.buffer_text = self.draft_text.get("1.0", "end-1c")
        self.exit_draft_edit(restore_target=False)
        self.handle_enter_action()
        return "break"

    def _on_draft_ctrl_enter(self, _event) -> str:
        self.buffer_text = self.draft_text.get("1.0", "end-1c")
        self.exit_draft_edit(restore_target=False)
        self.trigger_ai("check")
        return "break"

    def _on_draft_escape(self, _event) -> str:
        self.exit_draft_edit(restore_target=True)
        return "break"

    def _on_draft_focus_out(self, _event=None) -> None:
        def _check():
            if not self.draft_editing:
                return
            if time.monotonic() - self._edit_entered_at < 0.5:
                return
            fw = self.root.focus_get()
            if fw is None or str(fw).startswith(str(self.draft_win)) is False:
                fg = user32.GetForegroundWindow()
                if fg != get_tk_hwnd(self.draft_win):
                    self.exit_draft_edit(restore_target=False)
        self.root.after(80, _check)

    def handle_enter_action(self) -> None:
        if not self.buffer_text:
            return
        action = self.cfg.get("buffered_enter_action", "check")
        if action == "commit":
            self.commit_raw_now()
        else:
            if not self._has_enough_chars(self.buffer_text):
                self.commit_raw_now()
            else:
                self.trigger_ai("check")

    def _pending_indices(self) -> List[int]:
        return [i for i, x in enumerate(self.issues) if x.get("decision") == "pending"]

    # ---------------- State & Polling ----------------
    def _write_state_file(self, force: bool = False) -> None:
        excluded = {p.lower() for p in self.cfg.get("excluded_processes", [])}
        # pass=1 when user is actively editing INSIDE our own buffer/review windows
        # so Rime types directly into our Text box instead of re-intercepting!
        is_excl = 1 if (self.draft_editing or self.mode == "edit" or self.target_proc_name.lower() in excluded) else 0
        has_buf = 1 if self.buffer_text else 0
        has_pend = 1 if len(self._pending_indices()) > 0 else 0
        state_str = f"pass={is_excl} buf={has_buf} pend={has_pend}\n"
        if force or state_str != self.last_state_written:
            self.last_state_written = state_str
            try:
                tmp = STATE_PATH + ".tmp"
                with open(tmp, "w", encoding="utf-8") as f:
                    f.write(state_str)
                os.replace(tmp, STATE_PATH)
            except Exception:
                pass

    def _poll_foreground_and_config(self) -> None:
        # Track active non-self target window & its focused child control (for exact cursor restore)
        try:
            fg = user32.GetForegroundWindow()
            if fg:
                own = {get_tk_hwnd(self.draft_win), get_tk_hwnd(self.review_win)}
                if self.settings_win and self.settings_win.winfo_exists():
                    own.add(get_tk_hwnd(self.settings_win))
                if fg not in own:
                    if self.draft_editing and (time.monotonic() - self._edit_entered_at >= 0.6):
                        self.exit_draft_edit(restore_target=False)
                    _, pname = get_hwnd_process_info(fg)
                    if pname.lower() != "pythonw.exe" and pname.lower() != "python.exe":
                        if self.target_hwnd and self.target_hwnd != fg:
                            self._pinned_pos = None
                            self._reset_session_anchor()
                            self._target_switched_wall = time.time()
                        self.target_hwnd = fg
                        self.target_proc_name = pname
                        fchild = get_focused_child_hwnd(fg)
                        if fchild:
                            self.target_focus_hwnd = fchild
        except Exception:
            pass

        # NOTE: Do NOT re-position draft_win during polling while already visible,
        # so the floating box stays 100% frozen with zero jumping or flickering mid-sentence.

        if self.cfg.get("theme") != getattr(self, "_applied_theme", None):
            self._applied_theme = self.cfg.get("theme", "dark")
            self.apply_theme()

        # Hot-reload config if edited externally
        try:
            if os.path.exists(CONFIG_PATH):
                mt = os.path.getmtime(CONFIG_PATH)
                if mt > self.cfg_mtime:
                    self.cfg_mtime = mt
                    self.cfg = load_config()
                    self.apply_theme()
                    log_msg("config hot-reloaded")
        except Exception:
            pass

        self._write_state_file()
        self.root.after(120, self._poll_foreground_and_config)

    def _tick(self) -> None:
        try:
            while True:
                evt = self.event_q.get_nowait()
                self._handle_event(evt)
        except queue.Empty:
            pass
        self._check_fresh_caret_snap()
        self.root.after(25, self._tick)

    def _schedule_auto_check(self) -> None:
        if self._auto_check_timer is not None:
            try:
                self.root.after_cancel(self._auto_check_timer)
            except Exception:
                pass
            self._auto_check_timer = None

        def _fire():
            self._auto_check_timer = None
            cur = self.buffer_text
            if not cur or not self._has_enough_chars(cur):
                return
            # Adaptive dedup: skip if this exact text was already checked or is currently being checked
            if cur.strip() == self.last_checked_text.strip():
                return
            if self.ai_busy:
                if cur.strip() != self._in_flight_text.strip():
                    self._recheck_pending = True
            else:
                self.trigger_ai("check", is_auto=True)

        self._auto_check_timer = self.root.after(200, _fire)

    def _handle_event(self, evt: Dict[str, Any]) -> None:
        op = evt.get("op", "")
        if op == "preedit":
            if self.draft_editing:
                return
            self.live_preedit = str(evt.get("text") or "")
            raw_cands = evt.get("cands")
            parsed_cands: List[Dict[str, str]] = []
            if isinstance(raw_cands, list):
                for x in raw_cands:
                    if isinstance(x, dict):
                        parsed_cands.append({"t": str(x.get("t") or ""), "c": str(x.get("c") or "")})
                    else:
                        parsed_cands.append({"t": str(x), "c": ""})
            self.live_cands = parsed_cands
            try:
                self.live_sel = int(evt.get("sel") or 0)
            except Exception:
                self.live_sel = 0
            try:
                self.live_page = int(evt.get("page") or 0)
            except Exception:
                self.live_page = 0
            self.live_has_next = bool(evt.get("has_next", False))
            if self.live_preedit or self.live_cands:
                try:
                    _p = resolve_provider(self.cfg, "check")
                    if _p.get("api_base") and (_p.get("resolved_api_key") or _p.get("is_local")):
                        _HTTP_POOL.prewarm(_p["api_base"])
                except Exception:
                    pass
                self._show_draft()
            else:
                if not self.buffer_text and not self.ai_busy:
                    self._hide_all()
                else:
                    self._show_draft()
        elif op == "append":
            text = str(evt.get("text") or "")
            if not text:
                return
            self.live_preedit = ""
            self.live_cands = []
            self.buffer_text += text
            auto_chk = bool(evt.get("auto_check", False))
            punct_triggers = str(self.cfg.get("sentence_end_chars") or "。！？，；!?,;")
            if not auto_chk and any(ch in punct_triggers for ch in text):
                auto_chk = True
            self._write_state_file()
            try:
                _p = resolve_provider(self.cfg, "check")
                if _p.get("api_base") and (_p.get("resolved_api_key") or _p.get("is_local")):
                    _HTTP_POOL.prewarm(_p["api_base"])
            except Exception:
                pass
            self._show_draft()
            if (
                auto_chk
                and self.cfg.get("auto_check_on_sentence_end", True)
                and self._has_enough_chars(self.buffer_text)
            ):
                self._schedule_auto_check()
        elif op == "backspace":
            if self.buffer_text:
                self.buffer_text = self.buffer_text[:-1]
                # Prune issues beyond new text length
                self.issues = [i for i in self.issues if i["end"] <= len(self.buffer_text)]
                self.checked_prefix_len = min(self.checked_prefix_len, len(self.buffer_text))
                if self.issues:
                    self.issue_idx = min(self.issue_idx, len(self.issues) - 1)
                self._write_state_file()
                if not self.buffer_text and not self.live_preedit:
                    self._hide_all()
                else:
                    self._show_draft()
        elif op == "backspace_word":
            if self.buffer_text:
                s = re.sub(r"(\s+|[A-Za-z0-9_]+|[\u4e00-\u9fff]{1,2}|[^\w\s]+)$", "", self.buffer_text)
                if s == self.buffer_text:
                    s = self.buffer_text[:-1]
                self.buffer_text = s
                self.issues = [i for i in self.issues if i["end"] <= len(self.buffer_text)]
                self.checked_prefix_len = min(self.checked_prefix_len, len(self.buffer_text))
                if self.issues:
                    self.issue_idx = min(self.issue_idx, len(self.issues) - 1)
                self._write_state_file()
                if not self.buffer_text and not self.live_preedit:
                    self._hide_all()
                else:
                    self._show_draft()
        elif op == "buf_space":
            self.handle_buffer_space()
        elif op == "buf_enter":
            self.handle_buffer_enter()
        elif op == "buf_tab":
            self.inline_next_issue()
        elif op == "buf_shift_tab":
            self.inline_prev_issue()
        elif op == "enter":
            if self.buffer_text:
                self.handle_buffer_enter()
        elif op == "edit":
            if self.buffer_text:
                self.enter_draft_edit()
        elif op == "check":
            if self.buffer_text and not self.ai_busy:
                self.trigger_ai("check", is_auto=False)
        elif op == "polish":
            if self.buffer_text and not self.ai_busy:
                self.trigger_ai("polish", is_auto=False)
        elif op == "ai_accept":
            self.inline_accept_current()
        elif op == "ai_skip":
            self.inline_skip_current()
        elif op == "ai_accept_all":
            self.inline_accept_all()
        elif op == "ai_toggle_polish":
            self.inline_toggle_polish()
        elif op == "ai_prev":
            self.inline_prev_issue()
        elif op == "ai_next":
            self.inline_next_issue()
        elif op == "commit_raw":
            if self.buffer_text:
                self.commit_raw_now()
        elif op == "clear":
            self.clear_buffer()
        elif op == "toggle":
            enabled = bool(evt.get("enabled", True))
            if not enabled:
                self.live_preedit = ""
                self.live_cands = []
                self.exit_draft_edit(restore_target=False)
                self._hide_all()
        elif op == "settings":
            self.open_settings()

    def _has_enough_chars(self, text: str) -> bool:
        clean = re.sub(r"[\s\W_]+", "", text, flags=re.UNICODE)
        return len(clean) >= int(self.cfg.get("min_chars_for_ai", 3))

    # ---------------- UI Modes (Compact Single Window — Inline Diff Only, No Bottom Pane) ----------------
    def _render_inline_ai_pane(self) -> None:
        t = get_theme(self.cfg)
        self.ai_model_lbl.config(text=self.model_label or "")
        pending = self._pending_indices()

        if self.ai_busy:
            self.ai_status_lbl.config(text="· AI 查错中…", fg=t["yellow"])
            return

        if self.ai_error:
            self.ai_status_lbl.config(text=f"· AI 异常: {self.ai_error[:30]}", fg=t["red"])
            return

        if not self.ai_has_result:
            self.ai_status_lbl.config(text="· AI 校对就绪", fg=t["muted"])
            return

        n = len(self.issues)
        if not pending:
            if n > 0:
                self.ai_status_lbl.config(text="· 已处理全部建议", fg=t["green"])
            else:
                self.ai_status_lbl.config(text="· 无错别字", fg=t["green"])
            return

        if self.issue_idx not in pending:
            self.issue_idx = pending[0]
        pos_in_pend = pending.index(self.issue_idx) + 1
        mode_tag = "润色" if self.show_polish else "待处理"
        self.ai_status_lbl.config(text=f"· {mode_tag} {pos_in_pend}/{len(pending)}", fg=t["yellow"])

    def _show_draft(self) -> None:
        self.mode = "checking" if self.ai_busy else "draft"
        t = get_theme(self.cfg)
        if not self.draft_editing:
            self.draft_badge.config(
                text="● 输入中" if self.live_preedit else "● 缓冲中",
                fg=t["accent"],
            )
        self.draft_count.config(text=f"{len(self.buffer_text)} 字")
        self._sync_draft_text_widget(self.buffer_text, "" if self.draft_editing else self.live_preedit)
        self._sync_cand_strip()
        self._render_inline_ai_pane()
        if not self._draft_visible:
            self._draft_visible = True
            self._session_started_at = time.monotonic()
            self._position_window(self.draft_win, force=True)
            self.draft_win.deiconify()
            if not self.draft_editing:
                set_no_activate_style(self.draft_win)
        elif self._session_above and self._pinned_pos is None and self._session_anchor_rc is not None:
            # Keep bottom edge glued 6px above caret ONLY if multi-line wrapping changed height
            self.draft_win.update_idletasks()
            reqh = max(self.draft_win.winfo_reqheight(), 60)
            if reqh != self._last_placed_h:
                self._last_placed_h = reqh
                al, at, _, _ = self._session_anchor_rc
                _, mt, _, _ = get_monitor_work_area(al, at)
                ax = self._session_anchor_x if self._session_anchor_x is not None else self.draft_win.winfo_x()
                ay = max(mt + 4, at - reqh - 6)
                self._session_anchor_y = ay
                self._last_placed_xy = (ax, ay)
                move_window_no_activate(self.draft_win, ax, ay)

    def _show_toast(self, msg: str, ms: int = 800) -> None:
        self.exit_draft_edit(restore_target=False)
        self.review_win.withdraw()
        t = get_theme(self.cfg)
        self.draft_badge.config(text=msg, fg=t["green"])
        self.draft_count.config(text="")
        self.ai_status_lbl.config(text="", fg=t["green"])
        self.ai_model_lbl.config(text="")
        self._sync_draft_text_widget("")
        self._sync_cand_strip()
        if not self._draft_visible:
            self._draft_visible = True
            self._position_window(self.draft_win, force=True)
            self.draft_win.deiconify()
            set_no_activate_style(self.draft_win)
        self.root.after(ms, lambda: self._hide_all() if not self.buffer_text and not self.live_preedit else self._show_draft())

    def _hide_all(self) -> None:
        self.exit_draft_edit(restore_target=False)
        self.mode = "idle"
        self._draft_visible = False
        self._reset_session_anchor()
        self.draft_win.withdraw()
        self.review_win.withdraw()

    def clear_buffer(self) -> None:
        self.ai_gen += 1
        self.ai_busy = False
        self._recheck_pending = False
        self.ai_error = ""
        self.ai_has_result = False
        self.checked_prefix_len = 0
        self.last_checked_text = ""
        self._in_flight_text = ""
        self.exit_draft_edit(restore_target=False, sync_text=False)
        self.buffer_text = ""
        self.live_preedit = ""
        self.live_cands = []
        self._sync_draft_text_widget("")
        self._sync_cand_strip()
        self.issues = []
        self.polished_text = ""
        self.show_polish = False
        self._write_state_file(force=True)
        self._hide_all()

    # ---------------- Non-Composing Space / Enter / Tab State Machine ----------------
    def handle_buffer_space(self) -> None:
        if not self.buffer_text:
            return
        if self.ai_busy:
            return
        pending = self._pending_indices()
        if pending:
            # Accept current pending suggestion & jump to next pending suggestion
            self.inline_accept_current()
        elif self.ai_has_result and self.buffer_text.strip() == self.last_checked_text.strip():
            # Already checked this exact text (e.g. triggered by trailing period) and 0 pending -> Space commits!
            self.commit_raw_now()
        else:
            # Never checked yet, or user appended new text after last checked punctuation -> trigger check!
            self.trigger_ai("check", is_auto=False)

    def handle_buffer_enter(self) -> None:
        if not self.buffer_text:
            return
        pending = self._pending_indices()
        if pending:
            # Keep original text (skip current pending suggestion) & jump to next
            self.inline_skip_current()
        else:
            # No pending suggestions (all decided / 0 issues / raw commit) -> Enter commits!
            self.commit_raw_now()

    # ---------------- Inline Non-Blocking Issue Actions ----------------
    def inline_accept_current(self) -> None:
        pending = self._pending_indices()
        if not pending:
            return
        if self.issue_idx not in pending:
            self.issue_idx = pending[0]
        iss = self.issues[self.issue_idx]
        s, e = iss["start"], iss["end"]
        if 0 <= s <= e <= len(self.buffer_text) and self.buffer_text[s:e] == iss["original"]:
            repl = iss["suggestion"]
            delta = len(repl) - (e - s)
            self.buffer_text = self.buffer_text[:s] + repl + self.buffer_text[e:]
            iss["end"] = s + len(repl)
            iss["decision"] = "accept"
            self.checked_prefix_len = max(0, self.checked_prefix_len + delta)
            for other in self.issues:
                if other is not iss and other["start"] >= e:
                    other["start"] += delta
                    other["end"] += delta
        else:
            iss["decision"] = "skip"

        # Jump to next pending suggestion after current index (or wrap)
        rem = self._pending_indices()
        if rem:
            after = [i for i in rem if i > self.issue_idx]
            self.issue_idx = after[0] if after else rem[0]
        elif self.checked_prefix_len >= len(self.buffer_text):
            self.last_checked_text = self.buffer_text
        self._write_state_file(force=True)
        self._show_draft()

    def inline_skip_current(self) -> None:
        pending = self._pending_indices()
        if not pending:
            return
        if self.issue_idx not in pending:
            self.issue_idx = pending[0]
        self.issues[self.issue_idx]["decision"] = "skip"
        rem = self._pending_indices()
        if rem:
            after = [i for i in rem if i > self.issue_idx]
            self.issue_idx = after[0] if after else rem[0]
        elif self.checked_prefix_len >= len(self.buffer_text):
            self.last_checked_text = self.buffer_text
        self._write_state_file(force=True)
        self._show_draft()

    def inline_prev_issue(self) -> None:
        pending = self._pending_indices()
        if not pending:
            return
        if self.issue_idx in pending:
            pos = pending.index(self.issue_idx)
            self.issue_idx = pending[(pos - 1) % len(pending)]
        else:
            self.issue_idx = pending[-1]
        self._show_draft()

    def inline_next_issue(self) -> None:
        pending = self._pending_indices()
        if not pending:
            return
        if self.issue_idx in pending:
            pos = pending.index(self.issue_idx)
            self.issue_idx = pending[(pos + 1) % len(pending)]
        else:
            self.issue_idx = pending[0]
        self._show_draft()

    def inline_accept_all(self) -> None:
        pending = self._pending_indices()
        if not pending:
            return
        delta_total = 0
        for iss in sorted(self.issues, key=lambda x: x["start"], reverse=True):
            if iss.get("decision") != "pending":
                continue
            s, e = iss["start"], iss["end"]
            if 0 <= s <= e <= len(self.buffer_text) and self.buffer_text[s:e] == iss["original"]:
                repl = iss["suggestion"]
                delta = len(repl) - (e - s)
                self.buffer_text = self.buffer_text[:s] + repl + self.buffer_text[e:]
                iss["end"] = s + len(repl)
                iss["decision"] = "accept"
                delta_total += delta
        self.checked_prefix_len = max(0, self.checked_prefix_len + delta_total)
        # Recompute clean spans since bulk-applied from right to left
        self.issues = [i for i in self.issues if i.get("decision") == "pending"]
        if self.checked_prefix_len >= len(self.buffer_text):
            self.last_checked_text = self.buffer_text
        self._write_state_file(force=True)
        self._show_draft()

    def inline_toggle_polish(self) -> None:
        if not self.polished_text or self.polished_text == self.buffer_text[: self.checked_prefix_len]:
            self.trigger_ai("polish", is_auto=False)
            return
        self.show_polish = not self.show_polish
        if self.show_polish:
            prefix = self.buffer_text[: self.checked_prefix_len]
            diff_issues = build_diff_issues(prefix, self.polished_text, kind="润色", reason="AI 润色建议")
            if diff_issues:
                self.issues = diff_issues
                self.issue_idx = 0
        self._write_state_file(force=True)
        self._show_draft()

    # ---------------- AI Proofread & Polish (Non-Blocking) ----------------
    def trigger_ai(self, task: str = "check", is_auto: bool = False) -> None:
        snapshot = self.buffer_text
        if not snapshot.strip():
            return
        if is_auto and task == "check":
            if snapshot.strip() == self.last_checked_text.strip():
                return
            if self.ai_busy and snapshot.strip() == self._in_flight_text.strip():
                return
        self.ai_gen += 1
        my_gen = self.ai_gen
        self.ai_busy = True
        self._in_flight_text = snapshot
        self.ai_error = ""
        self._recheck_pending = False
        self.mode = "checking"
        self._show_draft()

        def worker():
            try:
                res = call_ai(snapshot, self.cfg, task=task)
                self.root.after(0, lambda: self._on_ai_done(my_gen, snapshot, task, is_auto, res, None))
            except Exception as e:
                self.root.after(0, lambda: self._on_ai_done(my_gen, snapshot, task, is_auto, None, str(e)))

        threading.Thread(target=worker, daemon=True).start()

    def _on_ai_done(
        self, gen: int, snapshot: str, task: str, is_auto: bool, res: Optional[Dict[str, Any]], err: Optional[str]
    ) -> None:
        if gen != self.ai_gen:
            return
        self.ai_busy = False
        self._in_flight_text = ""

        if err:
            self.ai_error = err
            self._show_draft()
            return

        assert res is not None
        self.ai_error = ""
        self.ai_has_result = True
        self.review_base_text = snapshot
        self.last_checked_text = snapshot
        self.checked_prefix_len = len(snapshot)
        self.polished_text = res["polished"]
        self.model_label = res["model_label"]
        self.show_polish = (task == "polish")

        raw_list = res["issues"]
        # For polish mode (or if model only populated polished text), build inline diff spans
        if task == "polish" and self.polished_text and self.polished_text != snapshot:
            if not raw_list:
                raw_list = build_diff_issues(snapshot, self.polished_text, kind="润色", reason="AI 润色建议")

        # Keep only issues whose spans still match current buffer_text (even if user kept typing!)
        valid_issues = []
        for iss in raw_list:
            s, e = iss["start"], iss["end"]
            if 0 <= s <= e <= len(self.buffer_text) and self.buffer_text[s:e] == iss["original"]:
                valid_issues.append(iss)
        self.issues = valid_issues
        self.issue_idx = 0
        self._write_state_file(force=True)

        # Never steal focus or interrupt typing! Render inline diff directly inside the buffer.
        self._show_draft()

        # If user hit another punctuation while this check was in-flight, seamlessly run one follow-up check
        if self._recheck_pending and self.buffer_text != snapshot and self._has_enough_chars(self.buffer_text):
            self._recheck_pending = False
            self._schedule_auto_check()

    def _open_review(self) -> None:
        self.mode = "review"
        self.draft_win.withdraw()
        self._render_review()
        self._place_bottom_right(self.review_win)
        self.review_win.deiconify()
        self.review_win.lift()
        self.review_win.focus_force()

    def _render_review(self) -> None:
        n = len(self.issues)
        self.rev_model.config(text=self.model_label)
        self.rev_text.config(state="normal")
        self.rev_text.delete("1.0", "end")

        t = get_theme(self.cfg)
        if self.mode == "edit":
            self.rev_title.config(text="手动微调（Ctrl+Enter 提交，Esc 返回）", fg=t["yellow"])
            self.rev_text.insert("1.0", self.polished_text if self.show_polish else apply_issues(self.review_base_text, self.issues))
            self.issue_card.pack_forget()
            self.rev_text.focus_set()
            return

        if not self.issue_card.winfo_ismapped():
            self.issue_card.pack(fill="x", pady=(0, 8), before=self.btn_accept.master)

        if self.show_polish:
            self.rev_title.config(text="润色预览（Enter 提交润色版 / P 切回校对）", fg=t["green"])
            self.rev_text.insert("1.0", self.polished_text, "polish_hl")
            self.rev_text.config(state="disabled")
            self.issue_head.config(text="✨ 已切换至润色版", fg=t["green"])
            self.issue_diff.config(text=f"原文：{self.review_base_text[:45]}{'…' if len(self.review_base_text) > 45 else ''}", fg=t["muted"])
            self.issue_reason.config(text="按 Enter 提交润色结果，按 P 返回逐条错别字确认，按 S 直接提交原文。")
            self.btn_accept.config(text="提交润色版 (Enter)")
            return

        self.rev_title.config(text=f"AI 校对 ({min(self.issue_idx + 1, n)}/{n})" if n else "AI 校对 · 无错别字", fg=t["accent"])
        self.btn_accept.config(text="采纳 (Enter/Y)")

        # Build live preview reflecting decisions so far
        cursor = 0
        for idx, iss in enumerate(self.issues):
            s, e = iss["start"], iss["end"]
            if s < cursor:
                continue
            self.rev_text.insert("end", self.review_base_text[cursor:s])
            if iss["decision"] == "accept":
                self.rev_text.insert("end", iss["suggestion"], "accepted")
            elif idx == self.issue_idx:
                self.rev_text.insert("end", iss["original"], "cur_issue")
            elif iss["decision"] == "pending":
                self.rev_text.insert("end", iss["original"], "other_issue")
            else:
                self.rev_text.insert("end", iss["original"])
            cursor = e
        self.rev_text.insert("end", self.review_base_text[cursor:])
        self.rev_text.config(state="disabled")

        if n == 0:
            self.issue_head.config(text="✅ 未检测到明显错别字", fg=t["green"])
            self.issue_diff.config(text=self.review_base_text[:60], fg=t["fg"])
            self.issue_reason.config(text="按 Enter 提交原文，或按 R 调用润色模型优化表达。")
            self.btn_accept.config(text="提交原文 (Enter)")
        else:
            cur = self.issues[self.issue_idx]
            st_map = {"pending": "待确认", "accept": "已采纳", "skip": "已跳过"}
            self.issue_head.config(
                text=f"[{self.issue_idx + 1}/{n}] {cur['type']} · {st_map.get(cur['decision'], '')}",
                fg=t["yellow"],
            )
            self.issue_diff.config(text=f"“{cur['original']}”  ➜  “{cur['suggestion']}”", fg=t["fg_strong"])
            self.issue_reason.config(text=cur["reason"] or "点击采纳或跳过")

    def _on_review_key(self, event) -> str:
        ks = event.keysym
        ctrl = bool(event.state & 0x4)

        if self.mode == "edit":
            if ctrl and ks == "Return":
                final = self.rev_text.get("1.0", "end-1c")
                self._commit_final_text(final, consumed_len=len(self.review_base_text))
                return "break"
            if ks == "Escape":
                self.mode = "review"
                self._render_review()
                return "break"
            return ""

        if ks in ("Return", "y", "Y"):
            self.accept_current()
            return "break"
        if ks in ("Tab", "n", "N", "Right"):
            self.skip_current()
            return "break"
        if ks == "Left":
            if self.issues:
                self.issue_idx = max(0, self.issue_idx - 1)
                self._render_review()
            return "break"
        if ks in ("a", "A"):
            self.accept_all_and_commit()
            return "break"
        if ks in ("p", "P"):
            self.toggle_polish()
            return "break"
        if ks in ("r", "R"):
            self.trigger_ai("polish")
            return "break"
        if ks in ("e", "E"):
            self.enter_edit_mode()
            return "break"
        if ks in ("s", "S"):
            self.commit_raw_from_review()
            return "break"
        if ks == "Escape":
            self.review_win.withdraw()
            self.mode = "draft"
            if self.buffer_text:
                self._show_draft()
            focus_window(self.target_hwnd, self.target_focus_hwnd)
            return "break"
        return "break"

    def accept_current(self) -> None:
        if self.mode == "edit":
            final = self.rev_text.get("1.0", "end-1c")
            self._commit_final_text(final, consumed_len=len(self.review_base_text))
            return
        if self.show_polish:
            self._commit_final_text(self.polished_text, consumed_len=len(self.review_base_text))
            return
        if not self.issues:
            self._commit_final_text(self.review_base_text, consumed_len=len(self.review_base_text))
            return
        self.issues[self.issue_idx]["decision"] = "accept"
        self._advance_or_finish()

    def skip_current(self) -> None:
        if self.show_polish:
            self.show_polish = False
            self._render_review()
            return
        if not self.issues:
            self._commit_final_text(self.review_base_text, consumed_len=len(self.review_base_text))
            return
        self.issues[self.issue_idx]["decision"] = "skip"
        self._advance_or_finish()

    def _advance_or_finish(self) -> None:
        if self.issue_idx + 1 < len(self.issues):
            self.issue_idx += 1
            self._render_review()
        else:
            final = apply_issues(self.review_base_text, self.issues)
            self._commit_final_text(final, consumed_len=len(self.review_base_text))

    def accept_all_and_commit(self) -> None:
        final = self.polished_text if self.show_polish else apply_issues(self.review_base_text, self.issues, accept_all=True)
        self._commit_final_text(final, consumed_len=len(self.review_base_text))

    def toggle_polish(self) -> None:
        self.show_polish = not self.show_polish
        self._render_review()

    def enter_edit_mode(self) -> None:
        self.mode = "edit"
        self._render_review()

    def commit_raw_from_review(self) -> None:
        self._commit_final_text(self.review_base_text, consumed_len=len(self.review_base_text))

    def commit_raw_now(self) -> None:
        txt = self.buffer_text
        if txt:
            self.ai_gen += 1
            self.ai_busy = False
            self._commit_final_text(txt, consumed_len=len(txt), source_snapshot=txt)

    # ---------------- Target Window Commit ----------------
    def _commit_final_text(self, text: str, consumed_len: int = 0, source_snapshot: Optional[str] = None) -> None:
        if self.draft_editing:
            self.draft_editing = False
            self.draft_outer.config(bg="#3B4261")
            set_no_activate_style(self.draft_win)
        snap = self.review_base_text if source_snapshot is None else source_snapshot
        if consumed_len > 0 and self.buffer_text.startswith(snap[:consumed_len]):
            self.buffer_text = self.buffer_text[consumed_len:]
        elif consumed_len > 0 and consumed_len >= len(self.buffer_text):
            self.buffer_text = ""

        self.issues = []
        self.live_preedit = ""
        self.live_cands = []
        self.ai_has_result = False
        self.ai_error = ""
        self.checked_prefix_len = 0
        self.last_checked_text = ""
        self._in_flight_text = ""
        self._recheck_pending = False
        self.show_polish = False
        self._reset_session_anchor()
        self.review_win.withdraw()
        self.mode = "draft" if self.buffer_text else "idle"
        self._write_state_file()

        if self.buffer_text:
            self._show_draft()
        else:
            self._draft_visible = False
            self.draft_win.withdraw()

        hwnd = self.target_hwnd
        focus_hwnd = self.target_focus_hwnd
        cfg = self.cfg

        def _update_self_after_commit():
            if not text:
                return
            pid, pname = get_hwnd_process_info(hwnd)
            if is_process_elevated(pid) and not is_process_elevated(os.getpid()):
                # UIPI block: copy to clipboard and inform user
                set_clipboard_text(text)
                self.root.after(0, lambda: self._show_toast(f"目标({pname})为管理员权限，已复制到剪贴板", 2200))
                return

            focus_window(hwnd, focus_hwnd)
            time.sleep(max(0.02, float(cfg.get("auto_paste_delay_ms", 65)) / 1000.0))

            method = cfg.get("commit_method", "clipboard")
            if method == "unicode":
                send_unicode_text(text)
                return

            old_clip = get_clipboard_text() if cfg.get("restore_clipboard", True) else None
            if set_clipboard_text(text):
                time.sleep(0.02)
                send_ctrl_v()
                if cfg.get("restore_clipboard", True) and old_clip is not None:
                    time.sleep(max(0.12, float(cfg.get("clipboard_restore_delay_ms", 300)) / 1000.0))
                    set_clipboard_text(old_clip)
            else:
                # Fallback to unicode SendInput
                send_unicode_text(text)

        threading.Thread(target=_update_self_after_commit, daemon=True).start()

    # ---------------- Settings ----------------
    def _preview_theme(self, theme_key: Optional[str]) -> None:
        self._applied_theme = theme_key or self.cfg.get("theme", "dark")
        self.apply_theme(self._applied_theme)

    def open_settings(self) -> None:
        if self.settings_win and self.settings_win.winfo_exists():
            self.settings_win.lift()
            self.settings_win.focus_force()
            return
        self.settings_win = SettingsDialog(
            self.root, self.cfg, self._on_settings_saved, on_preview_theme=self._preview_theme
        )

    def _on_settings_saved(self, new_cfg: Dict[str, Any]) -> None:
        self.cfg = new_cfg
        self.cfg_mtime = os.path.getmtime(CONFIG_PATH) if os.path.exists(CONFIG_PATH) else time.time()
        self._applied_theme = self.cfg.get("theme", "dark")
        self.apply_theme(self._applied_theme)
        self._write_state_file(force=True)
        try:
            _p = resolve_provider(self.cfg, "check")
            if _p.get("api_base") and (_p.get("resolved_api_key") or _p.get("is_local")):
                _HTTP_POOL.prewarm(_p["api_base"])
        except Exception:
            pass
        self._show_toast("✅ AI 设置已保存", 1000)

    def run(self) -> None:
        self.root.mainloop()


# ---------------------------------------------------------------------------
# Single-instance guard
# ---------------------------------------------------------------------------
def ensure_single_instance() -> bool:
    if os.path.exists(PID_PATH):
        try:
            old_pid = int(open(PID_PATH, "r", encoding="utf-8").read().strip())
            if old_pid > 0 and old_pid != os.getpid():
                proc = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, old_pid)
                if proc:
                    try:
                        _, name = get_hwnd_process_info(0)
                        buf = ctypes.create_unicode_buffer(512)
                        size = wintypes.DWORD(512)
                        if kernel32.QueryFullProcessImageNameW(proc, 0, buf, ctypes.byref(size)):
                            if "python" in os.path.basename(buf.value).lower():
                                return False
                    finally:
                        kernel32.CloseHandle(proc)
        except Exception:
            pass
    try:
        with open(PID_PATH, "w", encoding="utf-8") as f:
            f.write(str(os.getpid()))
    except Exception:
        pass
    return True


def main() -> None:
    if not ensure_single_instance():
        if "--settings" in sys.argv:
            try:
                with open(QUEUE_PATH, "a", encoding="utf-8") as f:
                    f.write('{"op":"settings"}\n')
            except Exception as e:
                log_msg(f"forward settings err: {e}")
        else:
            log_msg("already running, exiting duplicate instance")
        sys.exit(0)
    try:
        app = AIBufferApp()
        app.run()
    except Exception as e:
        log_msg(f"fatal: {e}")
        raise


if __name__ == "__main__":
    main()
