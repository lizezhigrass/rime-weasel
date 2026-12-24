use ai_buffer_core::ipc::read_caret_rect;
use std::ffi::OsStr;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, POINT,
    RECT,
};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CreateMutexW, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    OpenProcessToken, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, PROCESS_SYSTEM_DPI_AWARE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, SendInput, SetFocus, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, VK_CONTROL, VK_LCONTROL,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
    VK_SPACE, VK_V,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindow,
    IsWindowVisible, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, GUITHREADINFO,
    GWL_EXSTYLE, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOSIZE, SW_SHOWNORMAL,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

const CF_UNICODETEXT: u32 = 13;

static CACHED_WEASEL_PANEL: AtomicIsize = AtomicIsize::new(0);

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn enable_per_monitor_dpi() {
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            let _ = SetProcessDpiAwareness(PROCESS_SYSTEM_DPI_AWARE);
        }
    }
}

pub fn get_window_dpi(hwnd: HWND) -> u32 {
    unsafe {
        let dpi = if !hwnd.is_null() {
            GetDpiForWindow(hwnd)
        } else {
            0
        };
        if dpi >= 72 {
            dpi
        } else {
            96
        }
    }
}

pub fn acquire_single_instance_mutex(name: &str) -> Option<HANDLE> {
    let wname = to_wide(name);
    unsafe {
        let h = CreateMutexW(null(), 0, wname.as_ptr());
        if h.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return None;
        }
        Some(h)
    }
}

pub fn get_hwnd_process_info(hwnd: HWND) -> (u32, String) {
    if hwnd.is_null() {
        return (0, String::new());
    }
    unsafe {
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 {
            return (0, String::new());
        }
        let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if hproc.is_null() {
            return (pid, String::new());
        }
        let mut buf = vec![0u16; 512];
        let mut sz = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(hproc, 0, buf.as_mut_ptr(), &mut sz);
        CloseHandle(hproc);
        if ok != 0 {
            let full = from_wide(&buf[..sz as usize]);
            let base = Path::new(&full)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            (pid, base)
        } else {
            (pid, String::new())
        }
    }
}

pub fn is_process_elevated(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let hproc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if hproc.is_null() {
            // Access denied on OpenProcess for a foreign PID usually means higher integrity (admin)
            return pid != GetCurrentProcessId();
        }
        let mut token: HANDLE = null_mut();
        let mut elevated = false;
        if OpenProcessToken(hproc, TOKEN_QUERY, &mut token) != 0 && !token.is_null() {
            let mut elev: TOKEN_ELEVATION = zeroed();
            let mut ret_len: u32 = 0;
            if GetTokenInformation(
                token,
                TokenElevation,
                &mut elev as *mut _ as *mut _,
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            ) != 0
            {
                elevated = elev.TokenIsElevated != 0;
            }
            CloseHandle(token);
        }
        CloseHandle(hproc);
        elevated
    }
}

pub fn get_focused_child_hwnd(top_hwnd: HWND) -> HWND {
    if top_hwnd.is_null() {
        return null_mut();
    }
    unsafe {
        if IsWindow(top_hwnd) == 0 {
            return null_mut();
        }
        let tid = GetWindowThreadProcessId(top_hwnd, null_mut());
        if tid == 0 {
            return null_mut();
        }
        let mut gti: GUITHREADINFO = zeroed();
        gti.cbSize = size_of::<GUITHREADINFO>() as u32;
        if GetGUIThreadInfo(tid, &mut gti) != 0 {
            gti.hwndFocus
        } else {
            null_mut()
        }
    }
}

pub fn get_monitor_work_area(x: i32, y: i32) -> (i32, i32, i32, i32) {
    unsafe {
        let hm = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if !hm.is_null() {
            let mut mi: MONITORINFO = zeroed();
            mi.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(hm, &mut mi) != 0 {
                let r = mi.rcWork;
                return (r.left, r.top, r.right, r.bottom);
            }
        }
        (0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN) - 48)
    }
}

struct EnumPanelCtx {
    target_pid: u32,
    found_vis: HWND,
    found_any: HWND,
}

unsafe extern "system" fn enum_atl_panel_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam as *mut EnumPanelCtx);
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != ctx.target_pid {
        return 1;
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
    if n > 0 {
        let name = String::from_utf16_lossy(&cls[..n as usize]);
        if name.starts_with("ATL:") {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_TOOLWINDOW) != 0 {
                if IsWindowVisible(hwnd) != 0 {
                    if ctx.found_vis.is_null() {
                        ctx.found_vis = hwnd;
                    }
                } else if ctx.found_any.is_null() {
                    ctx.found_any = hwnd;
                }
            }
        }
    }
    1
}

fn find_atl_panel_for_pid(target_pid: u32) -> HWND {
    if target_pid == 0 {
        return null_mut();
    }
    let mut ctx = EnumPanelCtx {
        target_pid,
        found_vis: null_mut(),
        found_any: null_mut(),
    };
    unsafe {
        EnumWindows(Some(enum_atl_panel_cb), &mut ctx as *mut _ as LPARAM);
    }
    if !ctx.found_vis.is_null() {
        ctx.found_vis
    } else {
        ctx.found_any
    }
}

fn find_weasel_panel_hwnd(target_hwnd: HWND) -> HWND {
    unsafe {
        let fg = if !target_hwnd.is_null() {
            target_hwnd
        } else {
            GetForegroundWindow()
        };
        if !fg.is_null() {
            let mut fg_pid: u32 = 0;
            GetWindowThreadProcessId(fg, &mut fg_pid);
            if fg_pid != 0 {
                let p = find_atl_panel_for_pid(fg_pid);
                if !p.is_null() {
                    return p;
                }
            }
        }
        let cached = CACHED_WEASEL_PANEL.load(Ordering::Relaxed) as HWND;
        if !cached.is_null() && IsWindow(cached) != 0 {
            return cached;
        }
        let cls = to_wide("WeaselIPCWindow_1.0");
        let ipc = FindWindowW(cls.as_ptr(), null());
        if ipc.is_null() {
            return null_mut();
        }
        let mut wpid: u32 = 0;
        GetWindowThreadProcessId(ipc, &mut wpid);
        if wpid == 0 {
            return null_mut();
        }
        let srv = find_atl_panel_for_pid(wpid);
        if !srv.is_null() {
            CACHED_WEASEL_PANEL.store(srv as isize, Ordering::Relaxed);
        }
        srv
    }
}

/// Returns `(left, top, right, bottom, is_native_panel_visible)` in physical screen pixels.
pub fn get_caret_anchor_rect(
    caret_path: &Path,
    target_hwnd: HWND,
    min_caret_mtime: f64,
) -> Option<(i32, i32, i32, i32, bool)> {
    // Tier 1: Patched WeaselServer.exe direct UpdateInputPosition export
    if let Some((l, t, r, b)) = read_caret_rect(caret_path, 60.0, min_caret_mtime) {
        return Some((l, t, r, b, false));
    }

    unsafe {
        // Tier 2: Live VISIBLE WeaselPanel only (never trust stale hidden panel coordinates)
        let panel = find_weasel_panel_hwnd(target_hwnd);
        if !panel.is_null() && IsWindowVisible(panel) != 0 {
            let mut r: RECT = zeroed();
            if GetWindowRect(panel, &mut r) != 0 {
                let w = r.right - r.left;
                let h = r.bottom - r.top;
                if w > 0 && h > 0 && r.left > -10000 && r.top > -10000 {
                    return Some((r.left, r.top, r.right, r.bottom, true));
                }
            }
        }

        // Tier 3: Classic Win32 GetGUIThreadInfo caret rect
        let hwnd = if !target_hwnd.is_null() {
            target_hwnd
        } else {
            GetForegroundWindow()
        };
        if !hwnd.is_null() {
            let tid = GetWindowThreadProcessId(hwnd, null_mut());
            if tid != 0 {
                let mut gti: GUITHREADINFO = zeroed();
                gti.cbSize = size_of::<GUITHREADINFO>() as u32;
                if GetGUIThreadInfo(tid, &mut gti) != 0 && !gti.hwndCaret.is_null() {
                    let rc = gti.rcCaret;
                    if rc.right > rc.left || rc.bottom > rc.top {
                        let mut p1 = POINT { x: rc.left, y: rc.top };
                        let mut p2 = POINT { x: rc.right, y: rc.bottom };
                        ClientToScreen(gti.hwndCaret, &mut p1);
                        ClientToScreen(gti.hwndCaret, &mut p2);
                        return Some((p1.x, p1.y, p2.x, p2.y, false));
                    }
                }
            }
        }
    }

    // Tier 1b: Fall back to very recent ai_buffer_caret.txt (<= 2.0s) even if slightly older
    // than target_switched_wall (handles rapid focus bounces to the same caret rect).
    if min_caret_mtime > 0.0 {
        if let Some((l, t, r, b)) = read_caret_rect(caret_path, 2.0, 0.0) {
            return Some((l, t, r, b, false));
        }
    }
    None
}

pub fn focus_window(hwnd: HWND, focus_hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    unsafe {
        if IsWindow(hwnd) == 0 {
            return false;
        }
        let cur_fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !cur_fg.is_null() {
            GetWindowThreadProcessId(cur_fg, null_mut())
        } else {
            0
        };
        let target_tid = GetWindowThreadProcessId(hwnd, null_mut());
        if fg_tid != 0 && fg_tid != cur_tid {
            AttachThreadInput(cur_tid, fg_tid, 1);
        }
        if target_tid != 0 && target_tid != cur_tid {
            AttachThreadInput(cur_tid, target_tid, 1);
        }
        if cur_fg != hwnd {
            SetForegroundWindow(hwnd);
        }
        if !focus_hwnd.is_null() && IsWindow(focus_hwnd) != 0 {
            SetFocus(focus_hwnd);
        }
        if fg_tid != 0 && fg_tid != cur_tid {
            AttachThreadInput(cur_tid, fg_tid, 0);
        }
        if target_tid != 0 && target_tid != cur_tid {
            AttachThreadInput(cur_tid, target_tid, 0);
        }
        GetForegroundWindow() == hwnd
    }
}

pub fn set_no_activate_style(hwnd: HWND, no_activate: bool) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let new_ex = if no_activate {
            ex | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST
        } else {
            (ex & !WS_EX_NOACTIVATE) | WS_EX_TOOLWINDOW | WS_EX_TOPMOST
        };
        if new_ex != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);
        }
    }
}

pub fn move_window_no_activate(hwnd: HWND, x: i32, y: i32) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn move_resize_window_no_activate(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE);
    }
}

pub fn get_clipboard_sequence_number() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn get_clipboard_text(owner: HWND) -> Option<String> {
    unsafe {
        let mut opened = false;
        for _ in 0..8 {
            if OpenClipboard(owner) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !opened {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        let result = if !h.is_null() {
            let ptr = GlobalLock(h) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let s = String::from_utf16_lossy(slice);
                GlobalUnlock(h);
                Some(s)
            } else {
                None
            }
        } else {
            None
        };
        CloseClipboard();
        result
    }
}

/// Sets CF_UNICODETEXT using an explicit clipboard owner HWND (required by Win32
/// when calling EmptyClipboard so OLE/Excel clipboard viewers behave reliably).
/// Returns Ok(clipboard_sequence_number) on success, or Err(GetLastError()) on failure.
pub fn set_clipboard_text_with_owner(owner: HWND, text: &str) -> Result<u32, u32> {
    let wide = to_wide(text);
    let bytes = wide.len() * 2;
    unsafe {
        let mut last_err = 0u32;
        for _ in 0..30 {
            if OpenClipboard(owner) != 0 {
                EmptyClipboard();
                let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
                if hmem.is_null() {
                    last_err = GetLastError();
                    CloseClipboard();
                    return Err(last_err);
                }
                let ptr = GlobalLock(hmem) as *mut u16;
                if ptr.is_null() {
                    last_err = GetLastError();
                    GlobalFree(hmem);
                    CloseClipboard();
                    return Err(last_err);
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                GlobalUnlock(hmem);
                let res = SetClipboardData(CF_UNICODETEXT, hmem);
                if res.is_null() {
                    last_err = GetLastError();
                    GlobalFree(hmem);
                    CloseClipboard();
                    return Err(last_err);
                }
                CloseClipboard();
                return Ok(GetClipboardSequenceNumber());
            }
            last_err = GetLastError();
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        Err(last_err)
    }
}

/// Waits briefly until Space or modifier keys (Shift/Alt/Win/Ctrl) are physically
/// released so injected Ctrl+V is never mangled into Ctrl+Shift+V / Ctrl+Alt+V / Ctrl+Space.
pub fn wait_keys_released(max_wait_ms: u64) {
    let watch_vks: [i32; 12] = [
        VK_SPACE as i32,
        VK_SHIFT as i32,
        VK_LSHIFT as i32,
        VK_RSHIFT as i32,
        VK_MENU as i32,
        VK_LMENU as i32,
        VK_RMENU as i32,
        VK_LWIN as i32,
        VK_RWIN as i32,
        VK_CONTROL as i32,
        VK_LCONTROL as i32,
        VK_RCONTROL as i32,
    ];
    let start = std::time::Instant::now();
    let limit = std::time::Duration::from_millis(max_wait_ms);
    while start.elapsed() < limit {
        let any_down = unsafe {
            watch_vks
                .iter()
                .any(|&vk| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0)
        };
        if !any_down {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

pub fn send_ctrl_v() {
    let mk = |vk: u16, flags: u32| {
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    };
    let send_one = |inp: INPUT| unsafe {
        SendInput(1, &inp, size_of::<INPUT>() as i32);
    };
    // Split Ctrl down -> V down -> V up -> Ctrl up with real intervals so apps like
    // Excel that inspect GetAsyncKeyState(VK_CONTROL) when handling WM_KEYDOWN(VK_V)
    // always observe Ctrl held down.
    send_one(mk(VK_LCONTROL, 0));
    std::thread::sleep(std::time::Duration::from_millis(15));
    send_one(mk(VK_V, 0));
    std::thread::sleep(std::time::Duration::from_millis(20));
    send_one(mk(VK_V, KEYEVENTF_KEYUP));
    std::thread::sleep(std::time::Duration::from_millis(15));
    send_one(mk(VK_LCONTROL, KEYEVENTF_KEYUP));
}

pub fn send_vk(vk: u16) {
    let mk = |flags: u32| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let inputs = [mk(0), mk(KEYEVENTF_KEYUP)];
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
    }
}

pub fn send_unicode_text(text: &str) {
    if text.is_empty() {
        return;
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    for chunk in units.chunks(64) {
        let mut inputs = Vec::with_capacity(chunk.len() * 2);
        for &u in chunk {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: u,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: u,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32);
        }
        if units.len() > 64 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

pub fn open_file_in_shell(path: &Path) {
    let verb = to_wide("open");
    let file = to_wide(&path.to_string_lossy());
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn is_system_dark_mode() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD,
    };
    let subkey = to_wide("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let valname = to_wide("AppsUseLightTheme");
    let mut data: u32 = 1;
    let mut size: u32 = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            valname.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    if status == 0 {
        data == 0
    } else {
        false
    }
}
