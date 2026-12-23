use crate::win32_util::{
    focus_window, from_wide, get_caret_anchor_rect, get_monitor_work_area, get_window_dpi,
    move_resize_window_no_activate, move_window_no_activate, send_vk, set_no_activate_style,
    to_wide,
};
use ai_buffer_core::config::{get_theme, Config, Rgb, ThemePalette};
use ai_buffer_core::ipc::{file_mtime_secs, read_caret_rect};
use ai_buffer_core::state::{RenderSnapshot, SpanStyle, StatusTone};
use std::mem::{size_of, zeroed};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, FillRect, GetDC, GetTextExtentPoint32W,
    InvalidateRect, ReleaseDC, RoundRect, SelectObject, SetBkMode, SetTextColor, TextOutW,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_SWISS, FW_BOLD,
    FW_NORMAL, HBRUSH, HDC, HFONT, OUT_TT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_ESCAPE, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_SHIFT,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CallWindowProcW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
    DestroyWindow, GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, LoadCursorW, LoadIconW, PostMessageW, RegisterClassW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TrackPopupMenu, CS_DBLCLKS, CW_USEDEFAULT, ES_AUTOVSCROLL, ES_LEFT, ES_MULTILINE,
    GWLP_USERDATA, GWLP_WNDPROC, HWND_TOPMOST, IDC_ARROW, IDI_APPLICATION, LWA_ALPHA, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_CHAR,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONUP, WM_SETFONT, WNDCLASSW, WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_TRAY: u32 = WM_APP + 10;
pub const WM_APP_EDIT_COMMIT: u32 = WM_APP + 11;
pub const WM_APP_EDIT_CHECK: u32 = WM_APP + 12;
pub const WM_APP_EDIT_ESCAPE: u32 = WM_APP + 13;
pub const WM_APP_EDIT_CHANGED: u32 = WM_APP + 14;
pub const WM_APP_EDIT_FOCUS_OUT: u32 = WM_APP + 15;
pub const WM_APP_UI_ACTION: u32 = WM_APP + 16;

// UI Action codes sent via WPARAM of WM_APP_UI_ACTION
pub const ACT_EDIT: usize = 1;
pub const ACT_CHECK: usize = 2;
pub const ACT_POLISH: usize = 3;
pub const ACT_COMMIT: usize = 4;
pub const ACT_CLEAR: usize = 5;
pub const ACT_SETTINGS: usize = 6;
pub const ACT_THEME_DARK: usize = 10;
pub const ACT_THEME_BLACK: usize = 11;
pub const ACT_THEME_LIGHT: usize = 12;
pub const ACT_OPEN_JSON: usize = 13;
pub const ACT_QUIT: usize = 14;

#[derive(Clone, Copy)]
struct ClickRegion {
    rect: RECT,
    kind: RegionKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegionKind {
    HeaderBtn(usize),
    BufferBox,
    Candidate(usize),
    PagePrev,
    PageNext,
}

struct FontSet {
    dpi: u32,
    normal: HFONT,
    bold: HFONT,
    strike: HFONT,
    strike_bold: HFONT,
    underline: HFONT,
    small: HFONT,
    small_bold: HFONT,
    cand: HFONT,
    cand_bold: HFONT,
}

impl FontSet {
    fn create(dpi: u32) -> Self {
        let mk = |pt: f32, weight: i32, underline: u32, strike: u32| -> HFONT {
            let h = -((pt * dpi as f32 / 72.0).round() as i32);
            let face = to_wide("Microsoft YaHei UI");
            unsafe {
                CreateFontW(
                    h,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    underline,
                    strike,
                    DEFAULT_CHARSET as u32,
                    OUT_TT_PRECIS as u32,
                    CLIP_DEFAULT_PRECIS as u32,
                    CLEARTYPE_QUALITY as u32,
                    (DEFAULT_PITCH | FF_SWISS) as u32,
                    face.as_ptr(),
                )
            }
        };
        Self {
            dpi,
            normal: mk(10.5, FW_NORMAL as i32, 0, 0),
            bold: mk(10.5, FW_BOLD as i32, 0, 0),
            strike: mk(10.5, FW_NORMAL as i32, 0, 1),
            strike_bold: mk(10.5, FW_BOLD as i32, 0, 1),
            underline: mk(10.5, FW_NORMAL as i32, 1, 0),
            small: mk(8.5, FW_NORMAL as i32, 0, 0),
            small_bold: mk(8.5, FW_BOLD as i32, 0, 0),
            cand: mk(11.0, FW_NORMAL as i32, 0, 0),
            cand_bold: mk(11.0, FW_BOLD as i32, 0, 0),
        }
    }

    fn destroy(&mut self) {
        unsafe {
            for f in [
                self.normal,
                self.bold,
                self.strike,
                self.strike_bold,
                self.underline,
                self.small,
                self.small_bold,
                self.cand,
                self.cand_bold,
            ] {
                if !f.is_null() {
                    DeleteObject(f as _);
                }
            }
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        self.destroy();
    }
}

struct WrappedRun {
    text: String,
    style: SpanStyle,
    x: i32,
    w: i32,
}

struct WrappedLine {
    runs: Vec<WrappedRun>,
}

pub struct FloatingWindow {
    pub hwnd: HWND,
    pub edit_hwnd: HWND,
    edit_orig_proc: isize,
    edit_bg_brush: HBRUSH,
    caret_path: PathBuf,
    snapshot: RenderSnapshot,
    theme: ThemePalette,
    fonts: FontSet,
    regions: Vec<ClickRegion>,
    hover_idx: Option<usize>,
    visible: bool,
    cur_w: i32,
    cur_h: i32,
    buffer_rect: RECT,
    // Positioning & caret follow state
    pinned_pos: Option<(i32, i32)>,
    last_caret_pos: Option<(i32, i32)>,
    last_placed_xy: Option<(i32, i32)>,
    last_placed_h: i32,
    session_anchor_rc: Option<(i32, i32, i32, i32)>,
    session_anchor_x: Option<i32>,
    session_anchor_y: Option<i32>,
    session_above: bool,
    session_caret_mtime: f64,
    session_started_at: Instant,
    target_switched_wall: f64,
    // Drag state
    dragging: bool,
    drag_press_screen: (i32, i32),
    drag_win_origin: (i32, i32),
    // Target window info for candidate click / scroll forwarding
    pub target_hwnd: HWND,
    pub target_focus_hwnd: HWND,
    tray_added: bool,
}

impl FloatingWindow {
    pub fn create(caret_path: PathBuf, cfg: &Config) -> Box<Self> {
        let hinst = unsafe { GetModuleHandleW(null()) };
        let cls_name = to_wide("RimeAIBufferFloatWnd");
        unsafe {
            let wc = WNDCLASSW {
                style: CS_DBLCLKS,
                lpfnWndProc: Some(float_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: cls_name.as_ptr(),
            };
            RegisterClassW(&wc);
        }

        let theme = get_theme(&cfg.theme);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                cls_name.as_ptr(),
                to_wide("Rime AI 缓冲校对").as_ptr(),
                WS_POPUP,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                460,
                140,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            )
        };
        unsafe {
            SetLayeredWindowAttributes(hwnd, 0, 246, LWA_ALPHA);
        }

        let dpi = get_window_dpi(hwnd);
        let fonts = FontSet::create(dpi);
        let edit_bg_brush = unsafe { CreateSolidBrush(theme.card_bg.to_colorref()) };

        let edit_cls = to_wide("EDIT");
        let edit_hwnd = unsafe {
            CreateWindowExW(
                0,
                edit_cls.as_ptr(),
                to_wide("").as_ptr(),
                WS_CHILD | (ES_MULTILINE as u32) | (ES_AUTOVSCROLL as u32) | (ES_LEFT as u32),
                10,
                38,
                440,
                40,
                hwnd,
                2001 as _,
                hinst,
                null(),
            )
        };
        let edit_orig_proc = unsafe {
            PostMessageW(edit_hwnd, WM_SETFONT, fonts.normal as WPARAM, 1);
            SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_subclass_proc as *const () as isize)
        };

        let mut boxed = Box::new(Self {
            hwnd,
            edit_hwnd,
            edit_orig_proc,
            edit_bg_brush,
            caret_path,
            snapshot: RenderSnapshot {
                visible: false,
                editing: false,
                badge_text: String::new(),
                badge_tone: StatusTone::Accent,
                count_text: String::new(),
                ai_status_text: String::new(),
                ai_status_tone: StatusTone::Muted,
                model_label: String::new(),
                spans: Vec::new(),
                cands: Vec::new(),
                sel: 0,
                page: 0,
                has_next: false,
            },
            theme,
            fonts,
            regions: Vec::new(),
            hover_idx: None,
            visible: false,
            cur_w: 460,
            cur_h: 140,
            buffer_rect: RECT {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            pinned_pos: None,
            last_caret_pos: None,
            last_placed_xy: None,
            last_placed_h: 0,
            session_anchor_rc: None,
            session_anchor_x: None,
            session_anchor_y: None,
            session_above: false,
            session_caret_mtime: 0.0,
            session_started_at: Instant::now(),
            target_switched_wall: 0.0,
            dragging: false,
            drag_press_screen: (0, 0),
            drag_win_origin: (0, 0),
            target_hwnd: null_mut(),
            target_focus_hwnd: null_mut(),
            tray_added: false,
        });

        let ptr = (&mut *boxed) as *mut Self as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            SetWindowLongPtrW(edit_hwnd, GWLP_USERDATA, ptr);
        }
        boxed.add_tray_icon();
        boxed
    }

    fn add_tray_icon(&mut self) {
        unsafe {
            let mut nid: NOTIFYICONDATAW = zeroed();
            nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_APP_TRAY;
            nid.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
            let tip = to_wide("Rime AI 缓存校对 (双击打开设置)");
            let n = tip.len().min(nid.szTip.len() - 1);
            nid.szTip[..n].copy_from_slice(&tip[..n]);
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                self.tray_added = true;
            }
        }
    }

    pub fn remove_tray_icon(&mut self) {
        if self.tray_added {
            unsafe {
                let mut nid: NOTIFYICONDATAW = zeroed();
                nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = self.hwnd;
                nid.uID = 1;
                Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.tray_added = false;
        }
    }

    pub fn apply_theme(&mut self, theme_key: &str) {
        self.theme = get_theme(theme_key);
        unsafe {
            if !self.edit_bg_brush.is_null() {
                DeleteObject(self.edit_bg_brush as _);
            }
            self.edit_bg_brush = CreateSolidBrush(self.theme.card_bg.to_colorref());
            InvalidateRect(self.hwnd, null(), 0);
            if self.snapshot.editing {
                InvalidateRect(self.edit_hwnd, null(), 1);
            }
        }
    }

    pub fn on_target_window_changed(&mut self, now_wall: f64) {
        self.pinned_pos = None;
        self.reset_session_anchor();
        self.target_switched_wall = now_wall;
    }

    pub fn reset_session_anchor(&mut self) {
        self.session_anchor_rc = None;
        self.session_anchor_x = None;
        self.session_anchor_y = None;
        self.session_above = false;
        self.last_placed_xy = None;
        self.last_placed_h = 0;
    }

    fn scale(&self) -> f32 {
        self.fonts.dpi as f32 / 96.0
    }

    fn px(&self, logical: i32) -> i32 {
        (logical as f32 * self.scale()).round() as i32
    }

    fn ensure_dpi_fonts(&mut self) {
        let dpi = get_window_dpi(self.hwnd);
        if dpi != self.fonts.dpi {
            self.fonts = FontSet::create(dpi);
            unsafe {
                PostMessageW(self.edit_hwnd, WM_SETFONT, self.fonts.normal as WPARAM, 1);
            }
        }
    }

    fn measure_text(hdc: HDC, font: HFONT, text: &str) -> (i32, i32) {
        if text.is_empty() {
            return (0, 0);
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let old = SelectObject(hdc, font as _);
            let mut sz: SIZE = zeroed();
            GetTextExtentPoint32W(hdc, wide.as_ptr(), wide.len() as i32, &mut sz);
            SelectObject(hdc, old);
            (sz.cx, sz.cy)
        }
    }

    fn font_for_span(&self, style: SpanStyle) -> HFONT {
        match style {
            SpanStyle::Normal | SpanStyle::AddPend | SpanStyle::Accepted => self.fonts.normal,
            SpanStyle::CurArrow | SpanStyle::AddCur => self.fonts.bold,
            SpanStyle::DelPend => self.fonts.strike,
            SpanStyle::DelCur => self.fonts.strike_bold,
            SpanStyle::Preedit => self.fonts.underline,
        }
    }

    fn layout_spans(&self, hdc: HDC, max_w: i32) -> Vec<WrappedLine> {
        let mut lines: Vec<WrappedLine> = vec![WrappedLine { runs: Vec::new() }];
        let mut cur_x = 0i32;

        for span in &self.snapshot.spans {
            let font = self.font_for_span(span.style);
            let mut chunk = String::new();
            let mut chunk_w = 0i32;

            let flush_chunk = |lines: &mut Vec<WrappedLine>,
                               cur_x: &mut i32,
                               chunk: &mut String,
                               chunk_w: &mut i32| {
                if !chunk.is_empty() {
                    let s = std::mem::take(chunk);
                    let w = *chunk_w;
                    lines.last_mut().unwrap().runs.push(WrappedRun {
                        text: s,
                        style: span.style,
                        x: *cur_x,
                        w,
                    });
                    *cur_x += w;
                    *chunk_w = 0;
                }
            };

            for ch in span.text.chars() {
                if ch == '\r' {
                    continue;
                }
                if ch == '\n' {
                    flush_chunk(&mut lines, &mut cur_x, &mut chunk, &mut chunk_w);
                    lines.push(WrappedLine { runs: Vec::new() });
                    cur_x = 0;
                    continue;
                }
                let mut tmp = [0u8; 4];
                let ch_s = ch.encode_utf8(&mut tmp);
                let (cw, _) = Self::measure_text(hdc, font, ch_s);
                if cur_x + chunk_w + cw > max_w && (cur_x > 0 || chunk_w > 0) {
                    flush_chunk(&mut lines, &mut cur_x, &mut chunk, &mut chunk_w);
                    lines.push(WrappedLine { runs: Vec::new() });
                    cur_x = 0;
                }
                chunk.push(ch);
                chunk_w += cw;
            }
            flush_chunk(&mut lines, &mut cur_x, &mut chunk, &mut chunk_w);
        }
        lines
    }

    fn compute_dimensions(&self) -> (i32, i32, i32) {
        let pad_x = self.px(10);
        let pad_y = self.px(7);
        let win_w = self.px(460);
        let header_h = self.px(26);
        let gap1 = self.px(5);
        let buf_pad_x = self.px(8);
        let buf_pad_y = self.px(6);
        let line_h = self.px(21);
        let gap2 = self.px(4);
        let cand_h = self.px(30); // FIXED height -> 0px jitter on cand <-> non-cand!

        let text_max_w = win_w - pad_x * 2 - buf_pad_x * 2 - 2;
        let line_count = unsafe {
            let hdc = GetDC(self.hwnd);
            let n = if self.snapshot.editing {
                let raw = self.get_edit_text();
                let mut est = 0usize;
                for ln in raw.split('\n') {
                    let w: usize = ln.chars().map(|c| if c as u32 > 127 { 2 } else { 1 }).sum();
                    est += (w + 45) / 46;
                    if est == 0 {
                        est = 1;
                    }
                }
                est.clamp(1, 5)
            } else {
                self.layout_spans(hdc, text_max_w).len().clamp(1, 6)
            };
            ReleaseDC(self.hwnd, hdc);
            n as i32
        };

        let buf_h = line_count * line_h + buf_pad_y * 2;
        let win_h = 2 + pad_y * 2 + header_h + gap1 + buf_h + gap2 + cand_h;
        (win_w, win_h, buf_h)
    }

    pub fn update_snapshot(&mut self, snap: RenderSnapshot, cfg: &Config) {
        self.ensure_dpi_fonts();
        let was_editing = self.snapshot.editing;
        self.snapshot = snap;

        if !self.snapshot.visible {
            self.hide();
            return;
        }

        let (w, h, buf_h) = self.compute_dimensions();
        let size_changed = w != self.cur_w || h != self.cur_h;
        self.cur_w = w;
        self.cur_h = h;

        let pad_x = self.px(10);
        let pad_y = self.px(7);
        let header_h = self.px(26);
        let gap1 = self.px(5);
        self.buffer_rect = RECT {
            left: 1 + pad_x,
            top: 1 + pad_y + header_h + gap1,
            right: w - 1 - pad_x,
            bottom: 1 + pad_y + header_h + gap1 + buf_h,
        };

        if self.snapshot.editing {
            let inset_x = self.px(6);
            let inset_y = self.px(4);
            unsafe {
                SetWindowPos(
                    self.edit_hwnd,
                    null_mut(),
                    self.buffer_rect.left + inset_x,
                    self.buffer_rect.top + inset_y,
                    (self.buffer_rect.right - self.buffer_rect.left - inset_x * 2).max(40),
                    (self.buffer_rect.bottom - self.buffer_rect.top - inset_y * 2).max(20),
                    SWP_NOZORDER,
                );
                if !was_editing {
                    ShowWindow(self.edit_hwnd, SW_SHOW);
                }
            }
        } else if was_editing {
            unsafe {
                ShowWindow(self.edit_hwnd, SW_HIDE);
            }
        }

        if !self.visible {
            self.visible = true;
            self.session_started_at = Instant::now();
            self.position_window(cfg, true);
            unsafe {
                if self.snapshot.editing {
                    set_no_activate_style(self.hwnd, false);
                    ShowWindow(self.hwnd, SW_SHOW);
                } else {
                    set_no_activate_style(self.hwnd, true);
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                }
            }
        } else if size_changed {
            if self.session_above && self.pinned_pos.is_none() {
                if let Some((al, at, _, _)) = self.session_anchor_rc {
                    let (_, mt, _, _) = get_monitor_work_area(al, at);
                    let ax = self
                        .session_anchor_x
                        .unwrap_or_else(|| self.last_placed_xy.map(|p| p.0).unwrap_or(0));
                    let ay = (at - h - 6).max(mt + 4);
                    self.session_anchor_y = Some(ay);
                    self.last_placed_xy = Some((ax, ay));
                    self.last_placed_h = h;
                    move_resize_window_no_activate(self.hwnd, ax, ay, w, h);
                } else {
                    unsafe {
                        SetWindowPos(
                            self.hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            w,
                            h,
                            SWP_NOMOVE | SWP_NOACTIVATE,
                        );
                    }
                }
            } else {
                unsafe {
                    SetWindowPos(
                        self.hwnd,
                        HWND_TOPMOST,
                        0,
                        0,
                        w,
                        h,
                        SWP_NOMOVE | SWP_NOACTIVATE,
                    );
                }
            }
        }

        unsafe {
            InvalidateRect(self.hwnd, null(), 0);
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            self.reset_session_anchor();
            unsafe {
                ShowWindow(self.edit_hwnd, SW_HIDE);
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn enter_edit_mode(&mut self, initial_text: &str) {
        self.snapshot.editing = true;
        let wtxt = to_wide(initial_text);
        unsafe {
            set_no_activate_style(self.hwnd, false);
            SetWindowTextW(self.edit_hwnd, wtxt.as_ptr());
            ShowWindow(self.edit_hwnd, SW_SHOW);
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
            SetFocus(self.edit_hwnd);
            // Put caret at end of text
            let len = initial_text.encode_utf16().count();
            PostMessageW(self.edit_hwnd, 0x00B1 /* EM_SETSEL */, len, len as LPARAM);
        }
    }

    pub fn exit_edit_mode(&mut self, restore_target: bool) {
        self.snapshot.editing = false;
        unsafe {
            ShowWindow(self.edit_hwnd, SW_HIDE);
            set_no_activate_style(self.hwnd, true);
        }
        if restore_target && !self.target_hwnd.is_null() {
            focus_window(self.target_hwnd, self.target_focus_hwnd);
        }
    }

    pub fn get_edit_text(&self) -> String {
        unsafe {
            let len = GetWindowTextLengthW(self.edit_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            GetWindowTextW(self.edit_hwnd, buf.as_mut_ptr(), buf.len() as i32);
            from_wide(&buf).replace("\r\n", "\n")
        }
    }

    pub fn check_fresh_caret_snap(&mut self, cfg: &Config) {
        if !self.visible || self.snapshot.editing || self.pinned_pos.is_some() || !cfg.follow_caret {
            return;
        }
        let mt = file_mtime_secs(&self.caret_path);
        if mt <= self.session_caret_mtime || mt <= 0.0 {
            return;
        }
        self.session_caret_mtime = mt;
        let Some((al, at, _, _)) = read_caret_rect(&self.caret_path, 60.0, 0.0) else {
            return;
        };
        let Some((pal, pat, _, _)) = self.session_anchor_rc else {
            self.position_window(cfg, true);
            return;
        };
        let early = self.session_started_at.elapsed().as_secs_f64() < 0.40;
        let (dx_thr, dy_thr) = if early { (8, 8) } else { (80, 30) };
        if (al - pal).abs() > dx_thr || (at - pat).abs() > dy_thr {
            self.reset_session_anchor();
            self.position_window(cfg, true);
        }
    }

    pub fn position_window(&mut self, cfg: &Config, force: bool) {
        if !force && self.session_anchor_x.is_some() && self.session_anchor_y.is_some() {
            return;
        }
        let w = self.cur_w.max(240);
        let h = self.cur_h.max(60);

        let target_xy = if let Some((px, py)) = self.pinned_pos {
            let (ml, mt, mr, mb) = get_monitor_work_area(px, py);
            (
                px.clamp(ml + 4, (mr - w - 4).max(ml + 4)),
                py.clamp(mt + 4, (mb - h - 4).max(mt + 4)),
            )
        } else if cfg.follow_caret {
            let min_mt = if self.target_switched_wall > 0.0 {
                self.target_switched_wall - 0.15
            } else {
                0.0
            };
            if let Some((al, at, ar, ab, weasel_vis)) =
                get_caret_anchor_rect(&self.caret_path, self.target_hwnd, min_mt)
            {
                let (ml, mt, mr, mb) = get_monitor_work_area(al, at);
                let gap = 6;
                let mut place_above = weasel_vis || (ab + gap + h) > (mb - 4);
                if place_above && (at - gap - h) < (mt + 4) {
                    place_above = false;
                }
                let ax = al.clamp(ml + 6, (mr - w - 6).max(ml + 6));
                let ay = if place_above {
                    (at - h - gap).max(mt + 4)
                } else {
                    (ab + gap).min(mb - h - 4).max(mt + 4)
                };
                self.session_anchor_rc = Some((al, at, ar, ab));
                self.session_anchor_x = Some(ax);
                self.session_anchor_y = Some(ay);
                self.session_above = place_above;
                self.last_placed_h = h;
                self.session_caret_mtime = file_mtime_secs(&self.caret_path);
                self.last_caret_pos = Some((ax, ay));
                (ax, ay)
            } else {
                self.fallback_position(w, h)
            }
        } else {
            self.fallback_position(w, h)
        };

        if force || self.last_placed_xy != Some(target_xy) {
            self.last_placed_xy = Some(target_xy);
            move_resize_window_no_activate(self.hwnd, target_xy.0, target_xy.1, w, h);
        }
    }

    fn fallback_position(&mut self, w: i32, h: i32) -> (i32, i32) {
        let (ml, mt, mr, mb) = get_monitor_work_area(0, 0);
        let xy = if let Some((lx, ly)) = self.last_caret_pos {
            (
                lx.clamp(ml + 6, (mr - w - 6).max(ml + 6)),
                ly.clamp(mt + 4, (mb - h - 4).max(mt + 4)),
            )
        } else {
            ((mr - w - 32).max(ml + 6), (mb - h - 48).max(mt + 4))
        };
        self.session_anchor_x = Some(xy.0);
        self.session_anchor_y = Some(xy.1);
        xy
    }

    fn tone_color(&self, tone: StatusTone) -> Rgb {
        match tone {
            StatusTone::Muted => self.theme.muted,
            StatusTone::Accent => self.theme.accent,
            StatusTone::Green => self.theme.green,
            StatusTone::Yellow => self.theme.yellow,
            StatusTone::Red => self.theme.red,
        }
    }

    fn fill_round_rect(hdc: HDC, r: RECT, radius: i32, fill: Rgb, border: Option<Rgb>) {
        unsafe {
            let br = CreateSolidBrush(fill.to_colorref());
            let pen_col = border.unwrap_or(fill).to_colorref();
            let pen = CreatePen(PS_SOLID as i32, 1, pen_col);
            let old_br = SelectObject(hdc, br as _);
            let old_pen = SelectObject(hdc, pen as _);
            RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
            SelectObject(hdc, old_br);
            SelectObject(hdc, old_pen);
            DeleteObject(br as _);
            DeleteObject(pen as _);
        }
    }

    fn draw_text_at(hdc: HDC, font: HFONT, x: i32, y: i32, color: Rgb, text: &str) -> i32 {
        if text.is_empty() {
            return 0;
        }
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let old = SelectObject(hdc, font as _);
            SetBkMode(hdc, TRANSPARENT as i32);
            SetTextColor(hdc, color.to_colorref());
            TextOutW(hdc, x, y, wide.as_ptr(), wide.len() as i32);
            let mut sz: SIZE = zeroed();
            GetTextExtentPoint32W(hdc, wide.as_ptr(), wide.len() as i32, &mut sz);
            SelectObject(hdc, old);
            sz.cx
        }
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps: PAINTSTRUCT = zeroed();
            let hdc_screen = BeginPaint(self.hwnd, &mut ps);
            let mut rc: RECT = zeroed();
            GetClientRect(self.hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);

            let mem_dc = CreateCompatibleDC(hdc_screen);
            let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
            let old_bmp = SelectObject(mem_dc, bmp as _);

            // Outer border & background
            let border_col = if self.snapshot.editing {
                self.theme.border_edit
            } else {
                self.theme.border
            };
            let br_border = CreateSolidBrush(border_col.to_colorref());
            FillRect(mem_dc, &rc, br_border);
            DeleteObject(br_border as _);

            let inner = RECT {
                left: 1,
                top: 1,
                right: w - 1,
                bottom: h - 1,
            };
            let br_bg = CreateSolidBrush(self.theme.bg.to_colorref());
            FillRect(mem_dc, &inner, br_bg);
            DeleteObject(br_bg as _);

            self.regions.clear();
            let pad_x = self.px(10);
            let pad_y = self.px(7);
            let header_h = self.px(26);
            let btn_h = self.px(21);
            let btn_y = 1 + pad_y + (header_h - btn_h) / 2;

            // --- Header Buttons (right to left) ---
            let btns: &[(&str, Rgb, Rgb, usize)] = &[
                ("⚙", self.theme.btn_bg, self.theme.accent, ACT_SETTINGS),
                ("清空", self.theme.btn_bg, self.theme.red, ACT_CLEAR),
                ("上屏", self.theme.btn_bg, self.theme.btn_fg, ACT_COMMIT),
                ("润色", self.theme.green, self.theme.green_fg, ACT_POLISH),
                ("查错", self.theme.accent, self.theme.accent_fg, ACT_CHECK),
                ("编辑", self.theme.btn_bg, self.theme.yellow, ACT_EDIT),
            ];
            let mut rx = w - 1 - pad_x;
            for &(label, bg, fg, act) in btns {
                let (tw, th) = Self::measure_text(mem_dc, self.fonts.small_bold, label);
                let bw = tw + self.px(12);
                let br = RECT {
                    left: rx - bw,
                    top: btn_y,
                    right: rx,
                    bottom: btn_y + btn_h,
                };
                let reg_idx = self.regions.len();
                self.regions.push(ClickRegion {
                    rect: br,
                    kind: RegionKind::HeaderBtn(act),
                });
                let is_hover = self.hover_idx == Some(reg_idx);
                let bdr = if is_hover { Some(self.theme.accent) } else { None };
                Self::fill_round_rect(mem_dc, br, self.px(5), bg, bdr);
                Self::draw_text_at(
                    mem_dc,
                    self.fonts.small_bold,
                    br.left + (bw - tw) / 2,
                    br.top + (btn_h - th) / 2,
                    fg,
                    label,
                );
                rx -= bw + self.px(3);
            }

            // --- Header Left Status (clipped cleanly before buttons) ---
            let mut lx = 1 + pad_x;
            let (_, sth) = Self::measure_text(mem_dc, self.fonts.small_bold, "输入中");
            let ty = 1 + pad_y + (header_h - sth) / 2;
            let max_left = rx - self.px(6);

            let bw_badge = Self::draw_text_at(
                mem_dc,
                self.fonts.small_bold,
                lx,
                ty,
                self.tone_color(self.snapshot.badge_tone),
                &self.snapshot.badge_text,
            );
            lx += bw_badge + self.px(6);

            if !self.snapshot.count_text.is_empty() && lx < max_left {
                let cw = Self::draw_text_at(
                    mem_dc,
                    self.fonts.small,
                    lx,
                    ty,
                    self.theme.muted,
                    &self.snapshot.count_text,
                );
                lx += cw + self.px(6);
            }

            if !self.snapshot.ai_status_text.is_empty() && lx < max_left {
                // Truncate cleanly if needed
                let mut st = self.snapshot.ai_status_text.clone();
                while !st.is_empty()
                    && lx + Self::measure_text(mem_dc, self.fonts.small_bold, &st).0 > max_left
                {
                    st.pop();
                }
                let sw = Self::draw_text_at(
                    mem_dc,
                    self.fonts.small_bold,
                    lx,
                    ty,
                    self.tone_color(self.snapshot.ai_status_tone),
                    &st,
                );
                lx += sw + self.px(6);
            }

            if !self.snapshot.model_label.is_empty() && lx + self.px(24) < max_left {
                let mut ml = self.snapshot.model_label.clone();
                while !ml.is_empty()
                    && lx + Self::measure_text(mem_dc, self.fonts.small, &ml).0 > max_left
                {
                    ml.pop();
                }
                if !ml.is_empty() {
                    Self::draw_text_at(mem_dc, self.fonts.small, lx, ty, self.theme.hint, &ml);
                }
            }

            // --- Middle Buffer Box ---
            let buf_r = self.buffer_rect;
            Self::fill_round_rect(mem_dc, buf_r, self.px(6), self.theme.card_bg, None);
            if !self.snapshot.editing {
                self.regions.push(ClickRegion {
                    rect: buf_r,
                    kind: RegionKind::BufferBox,
                });
                let buf_pad_x = self.px(8);
                let buf_pad_y = self.px(6);
                let line_h = self.px(21);
                let max_text_w = (buf_r.right - buf_r.left - buf_pad_x * 2).max(60);
                let lines = self.layout_spans(mem_dc, max_text_w);
                let mut cur_y = buf_r.top + buf_pad_y;

                for line in lines.iter().take(6) {
                    for run in &line.runs {
                        let rx0 = buf_r.left + buf_pad_x + run.x;
                        let font = self.font_for_span(run.style);
                        let (_, rh) = Self::measure_text(mem_dc, font, &run.text);
                        let ry0 = cur_y + (line_h - rh) / 2;

                        let pill_bg = match run.style {
                            SpanStyle::DelCur => Some(self.theme.del_bg_cur),
                            SpanStyle::AddCur => Some(self.theme.add_bg_cur),
                            SpanStyle::DelPend => Some(self.theme.del_bg_pend),
                            _ => None,
                        };
                        if let Some(bg) = pill_bg {
                            let pr = RECT {
                                left: rx0,
                                top: cur_y + self.px(1),
                                right: rx0 + run.w,
                                bottom: cur_y + line_h - self.px(1),
                            };
                            Self::fill_round_rect(mem_dc, pr, self.px(4), bg, None);
                        }

                        let fg = match run.style {
                            SpanStyle::Normal => self.theme.fg,
                            SpanStyle::CurArrow => self.theme.arrow_fg,
                            SpanStyle::DelCur => self.theme.del_fg_cur,
                            SpanStyle::AddCur => self.theme.add_fg_cur,
                            SpanStyle::DelPend => self.theme.del_fg_pend,
                            SpanStyle::AddPend => self.theme.add_fg_pend,
                            SpanStyle::Accepted => self.theme.accepted_fg,
                            SpanStyle::Preedit => self.theme.accent,
                        };
                        Self::draw_text_at(mem_dc, font, rx0, ry0, fg, &run.text);
                    }
                    cur_y += line_h;
                }
            }

            // --- Bottom Fixed-Height Candidate Strip ---
            let cand_top = buf_r.bottom + self.px(4);
            let cand_h = self.px(30);
            if !self.snapshot.cands.is_empty() && !self.snapshot.editing {
                // Pager on right if multiple pages
                let mut max_cand_x = w - 1 - pad_x;
                if self.snapshot.page > 0 || self.snapshot.has_next {
                    let pbtn_h = self.px(22);
                    let pbtn_y = cand_top + (cand_h - pbtn_h) / 2;
                    let pbtn_w = self.px(22);

                    let next_r = RECT {
                        left: max_cand_x - pbtn_w,
                        top: pbtn_y,
                        right: max_cand_x,
                        bottom: pbtn_y + pbtn_h,
                    };
                    self.regions.push(ClickRegion {
                        rect: next_r,
                        kind: RegionKind::PageNext,
                    });
                    Self::fill_round_rect(mem_dc, next_r, self.px(4), self.theme.btn_bg, None);
                    let (gw, gh) = Self::measure_text(mem_dc, self.fonts.small_bold, ">");
                    Self::draw_text_at(
                        mem_dc,
                        self.fonts.small_bold,
                        next_r.left + (pbtn_w - gw) / 2,
                        next_r.top + (pbtn_h - gh) / 2,
                        if self.snapshot.has_next {
                            self.theme.fg
                        } else {
                            self.theme.hint
                        },
                        ">",
                    );
                    max_cand_x -= pbtn_w + self.px(4);

                    let plbl = format!("P{}", self.snapshot.page + 1);
                    let (pw, ph) = Self::measure_text(mem_dc, self.fonts.small, &plbl);
                    Self::draw_text_at(
                        mem_dc,
                        self.fonts.small,
                        max_cand_x - pw,
                        cand_top + (cand_h - ph) / 2,
                        self.theme.muted,
                        &plbl,
                    );
                    max_cand_x -= pw + self.px(4);

                    let prev_r = RECT {
                        left: max_cand_x - pbtn_w,
                        top: pbtn_y,
                        right: max_cand_x,
                        bottom: pbtn_y + pbtn_h,
                    };
                    self.regions.push(ClickRegion {
                        rect: prev_r,
                        kind: RegionKind::PagePrev,
                    });
                    Self::fill_round_rect(mem_dc, prev_r, self.px(4), self.theme.btn_bg, None);
                    Self::draw_text_at(
                        mem_dc,
                        self.fonts.small_bold,
                        prev_r.left + (pbtn_w - gw) / 2,
                        prev_r.top + (pbtn_h - gh) / 2,
                        if self.snapshot.page > 0 {
                            self.theme.fg
                        } else {
                            self.theme.hint
                        },
                        "<",
                    );
                    max_cand_x -= pbtn_w + self.px(6);
                }

                let mut cx = 1 + pad_x;
                let pill_h = self.px(26);
                let pill_y = cand_top + (cand_h - pill_h) / 2;
                for (idx, item) in self.snapshot.cands.iter().take(9).enumerate() {
                    let is_sel = idx == self.snapshot.sel;
                    let num_s = format!("{}. ", idx + 1);
                    let font_txt = if is_sel {
                        self.fonts.cand_bold
                    } else {
                        self.fonts.cand
                    };
                    let (nw, nh) = Self::measure_text(mem_dc, self.fonts.small, &num_s);
                    let (tw, th) = Self::measure_text(mem_dc, font_txt, &item.text);
                    let (cw, ch) = if !item.comment.is_empty() {
                        Self::measure_text(mem_dc, self.fonts.small, &item.comment)
                    } else {
                        (0, 0)
                    };
                    let pad_inner = self.px(7);
                    let cmt_gap = if cw > 0 { self.px(3) } else { 0 };
                    let pill_w = pad_inner * 2 + nw + tw + cmt_gap + cw;
                    if cx + pill_w > max_cand_x && idx > 0 {
                        break;
                    }
                    let pr = RECT {
                        left: cx,
                        top: pill_y,
                        right: cx + pill_w,
                        bottom: pill_y + pill_h,
                    };
                    let reg_idx = self.regions.len();
                    self.regions.push(ClickRegion {
                        rect: pr,
                        kind: RegionKind::Candidate(idx),
                    });
                    let is_hover = self.hover_idx == Some(reg_idx);
                    if is_sel {
                        Self::fill_round_rect(mem_dc, pr, self.px(5), self.theme.accent, None);
                    } else if is_hover {
                        Self::fill_round_rect(mem_dc, pr, self.px(5), self.theme.btn_bg, None);
                    }

                    let num_fg = if is_sel {
                        self.theme.accent_fg
                    } else {
                        self.theme.muted
                    };
                    let txt_fg = if is_sel {
                        self.theme.accent_fg
                    } else {
                        self.theme.fg_strong
                    };
                    let cmt_fg = if is_sel {
                        self.theme.accent_fg
                    } else {
                        self.theme.muted
                    };

                    let mut tx = cx + pad_inner;
                    Self::draw_text_at(
                        mem_dc,
                        self.fonts.small,
                        tx,
                        pill_y + (pill_h - nh) / 2 + self.px(1),
                        num_fg,
                        &num_s,
                    );
                    tx += nw;
                    Self::draw_text_at(
                        mem_dc,
                        font_txt,
                        tx,
                        pill_y + (pill_h - th) / 2,
                        txt_fg,
                        &item.text,
                    );
                    tx += tw + cmt_gap;
                    if cw > 0 {
                        Self::draw_text_at(
                            mem_dc,
                            self.fonts.small,
                            tx,
                            pill_y + (pill_h - ch) / 2 + self.px(1),
                            cmt_fg,
                            &item.comment,
                        );
                    }
                    cx += pill_w + self.px(3);
                }
            }

            BitBlt(hdc_screen, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            DeleteObject(bmp as _);
            DeleteDC(mem_dc);
            EndPaint(self.hwnd, &ps);
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> Option<usize> {
        for (i, r) in self.regions.iter().enumerate() {
            if x >= r.rect.left && x <= r.rect.right && y >= r.rect.top && y <= r.rect.bottom {
                return Some(i);
            }
        }
        None
    }

    fn forward_key_to_target(&self, vk: u16) {
        let hwnd = self.target_hwnd as usize;
        let fhwnd = self.target_focus_hwnd as usize;
        std::thread::spawn(move || {
            let h = hwnd as HWND;
            let fh = fhwnd as HWND;
            if !h.is_null() {
                unsafe {
                    if windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() != h {
                        focus_window(h, fh);
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                }
            }
            send_vk(vk);
        });
    }

    fn show_tray_menu(&self) {
        unsafe {
            let hmenu = CreatePopupMenu();
            AppendMenuW(
                hmenu,
                MF_STRING,
                ACT_SETTINGS,
                to_wide("打开 AI 独立设置...").as_ptr(),
            );
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
            let f_dark = if self.theme.key == "dark" {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let f_black = if self.theme.key == "black" {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            let f_light = if self.theme.key == "light" {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING | MF_UNCHECKED
            };
            AppendMenuW(hmenu, f_dark, ACT_THEME_DARK, to_wide("深色模式").as_ptr());
            AppendMenuW(
                hmenu,
                f_black,
                ACT_THEME_BLACK,
                to_wide("纯黑模式 (OLED)").as_ptr(),
            );
            AppendMenuW(hmenu, f_light, ACT_THEME_LIGHT, to_wide("浅色模式").as_ptr());
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
            AppendMenuW(
                hmenu,
                MF_STRING,
                ACT_OPEN_JSON,
                to_wide("打开配置文件 (JSON)").as_ptr(),
            );
            AppendMenuW(hmenu, MF_SEPARATOR, 0, null());
            AppendMenuW(hmenu, MF_STRING, ACT_QUIT, to_wide("退出后台服务").as_ptr());

            let mut pt: POINT = zeroed();
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            TrackPopupMenu(
                hmenu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                null(),
            );
            DestroyMenu(hmenu);
        }
    }
}

impl Drop for FloatingWindow {
    fn drop(&mut self) {
        self.remove_tray_icon();
        unsafe {
            if !self.edit_bg_brush.is_null() {
                DeleteObject(self.edit_bg_brush as _);
            }
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FloatingWindow;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let fw = &mut *ptr;
    let orig_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
        std::mem::transmute(fw.edit_orig_proc);

    match msg {
        WM_KEYDOWN => {
            let vk = wparam as u16;
            if vk == VK_ESCAPE {
                PostMessageW(fw.hwnd, WM_APP_EDIT_ESCAPE, 0, 0);
                return 0;
            }
            if vk == VK_RETURN {
                let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                let ctrl = (GetKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0;
                if ctrl {
                    PostMessageW(fw.hwnd, WM_APP_EDIT_CHECK, 0, 0);
                    return 0;
                }
                if !shift {
                    PostMessageW(fw.hwnd, WM_APP_EDIT_COMMIT, 0, 0);
                    return 0;
                }
            }
        }
        WM_CHAR => {
            if wparam == 0x0D || wparam == 0x1B {
                let shift = (GetKeyState(VK_SHIFT as i32) as u16 & 0x8000) != 0;
                if wparam == 0x1B || !shift {
                    return 0;
                }
            }
        }
        WM_KILLFOCUS => {
            PostMessageW(fw.hwnd, WM_APP_EDIT_FOCUS_OUT, 0, 0);
        }
        _ => {}
    }

    let r = CallWindowProcW(Some(orig_proc), hwnd, msg, wparam, lparam);
    if msg == WM_CHAR || msg == WM_KEYDOWN {
        PostMessageW(fw.hwnd, WM_APP_EDIT_CHANGED, 0, 0);
    }
    r
}

unsafe extern "system" fn float_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FloatingWindow;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let fw = &mut *ptr;

    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            fw.paint();
            return 0;
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            SetTextColor(hdc, fw.theme.fg.to_colorref());
            windows_sys::Win32::Graphics::Gdi::SetBkColor(hdc, fw.theme.card_bg.to_colorref());
            return fw.edit_bg_brush as LRESULT;
        }
        WM_MOUSEMOVE => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if fw.dragging {
                let mut pt: POINT = zeroed();
                GetCursorPos(&mut pt);
                let dx = pt.x - fw.drag_press_screen.0;
                let dy = pt.y - fw.drag_press_screen.1;
                if dx.abs() + dy.abs() >= 6 {
                    let nx = fw.drag_win_origin.0 + dx;
                    let ny = fw.drag_win_origin.1 + dy;
                    fw.pinned_pos = Some((nx, ny));
                    fw.last_placed_xy = Some((nx, ny));
                    move_window_no_activate(hwnd, nx, ny);
                }
                return 0;
            }
            let hit = fw.hit_test(x, y);
            if hit != fw.hover_idx {
                fw.hover_idx = hit;
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONDOWN => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if let Some(idx) = fw.hit_test(x, y) {
                match fw.regions[idx].kind {
                    RegionKind::HeaderBtn(act) => {
                        PostMessageW(hwnd, WM_APP_UI_ACTION, act, 0);
                    }
                    RegionKind::BufferBox => {
                        PostMessageW(hwnd, WM_APP_UI_ACTION, ACT_EDIT, 0);
                    }
                    RegionKind::Candidate(ci) => {
                        fw.forward_key_to_target(0x31 + ci as u16);
                    }
                    RegionKind::PagePrev => {
                        fw.forward_key_to_target(VK_PRIOR);
                    }
                    RegionKind::PageNext => {
                        fw.forward_key_to_target(VK_NEXT);
                    }
                }
                return 0;
            }
            // Start dragging window
            let mut pt: POINT = zeroed();
            GetCursorPos(&mut pt);
            let mut wr: RECT = zeroed();
            windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut wr);
            fw.dragging = true;
            fw.drag_press_screen = (pt.x, pt.y);
            fw.drag_win_origin = (wr.left, wr.top);
            SetCapture(hwnd);
            return 0;
        }
        WM_LBUTTONUP => {
            if fw.dragging {
                fw.dragging = false;
                ReleaseCapture();
            }
            return 0;
        }
        WM_LBUTTONDBLCLK => {
            let x = (lparam & 0xFFFF) as i16 as i32;
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            if fw.hit_test(x, y).is_none() {
                fw.pinned_pos = None;
                fw.reset_session_anchor();
                // Re-anchor on next tick / explicit call
                PostMessageW(hwnd, WM_APP_UI_ACTION, 99, 0);
            }
            return 0;
        }
        WM_MOUSEWHEEL => {
            if !fw.snapshot.cands.is_empty() && !fw.snapshot.editing {
                let delta = ((wparam >> 16) & 0xFFFF) as i16;
                fw.forward_key_to_target(if delta > 0 { VK_PRIOR } else { VK_NEXT });
                return 0;
            }
        }
        WM_APP_TRAY => {
            let ev = (lparam & 0xFFFF) as u32;
            if ev == WM_LBUTTONDBLCLK {
                PostMessageW(hwnd, WM_APP_UI_ACTION, ACT_SETTINGS, 0);
            } else if ev == WM_RBUTTONUP {
                fw.show_tray_menu();
            }
            return 0;
        }
        WM_COMMAND => {
            let cmd = (wparam & 0xFFFF) as usize;
            if cmd >= 1 && cmd <= 20 {
                PostMessageW(hwnd, WM_APP_UI_ACTION, cmd, 0);
                return 0;
            }
        }
        WM_DESTROY => {
            fw.remove_tray_icon();
            return 0;
        }
        _ => {}
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
