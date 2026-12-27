#![windows_subsystem = "windows"]

mod floating_ui;
mod settings_ui;
mod win32_util;

use ai_buffer_core::ai::{AiClient, AiResult};
use ai_buffer_core::config::{load_config, resolve_provider, save_config, Config};
use ai_buffer_core::ipc::{
    file_mtime_secs, log_msg, now_unix_secs, write_state_file, QueueReader, RimePaths,
};
use ai_buffer_core::state::{BufferAction, BufferState};
use ai_buffer_core::weasel_style::load_weasel_style;
use floating_ui::{
    FloatingWindow, ACT_CHECK, ACT_CLEAR, ACT_COMMIT, ACT_EDIT, ACT_OPEN_JSON, ACT_POLISH,
    ACT_QUIT, ACT_SETTINGS, ACT_THEME_BLACK, ACT_THEME_DARK, ACT_THEME_LIGHT, ACT_THEME_WEASEL,
    WM_APP_EDIT_CHANGED, WM_APP_EDIT_CHECK, WM_APP_EDIT_COMMIT, WM_APP_EDIT_ESCAPE,
    WM_APP_EDIT_FOCUS_OUT, WM_APP_UI_ACTION,
};
use settings_ui::{
    open_settings_window, SettingsResultSlot, WM_APP_SETTINGS_CLOSED, WM_APP_SETTINGS_SAVED,
    WM_APP_SETTINGS_THEME_PREVIEW,
};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::mem::zeroed;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use win32_util::{
    acquire_single_instance_mutex, enable_per_monitor_dpi, focus_window,
    get_clipboard_sequence_number, get_clipboard_text, get_focused_child_hwnd,
    get_hwnd_process_info, is_process_elevated, open_file_in_shell, send_ctrl_v,
    send_unicode_text, set_clipboard_text_with_owner, wait_keys_released,
};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetForegroundWindow, GetMessageW, KillTimer, PostMessageW, PostQuitMessage,
    SetTimer, TranslateMessage, MSG, WM_APP, WM_TIMER,
};

const TIMER_TICK_ID: usize = 1;
const TIMER_POLL_ID: usize = 2;
const TIMER_AUTO_CHECK_ID: usize = 3;
const TIMER_TOAST_ID: usize = 4;

const WM_APP_AI_DONE: u32 = WM_APP + 50;
const WM_APP_TOAST: u32 = WM_APP + 51;

struct AiDonePayload {
    gen: u64,
    snapshot: String,
    task: String,
    res: Result<AiResult, String>,
}

struct AppController {
    paths: RimePaths,
    cfg: Config,
    cfg_mtime: f64,
    weasel_yaml_mtime: f64,
    ai_client: AiClient,
    watcher: QueueReader,
    state: BufferState,
    float_win: Box<FloatingWindow>,
    settings_hwnd: HWND,
    settings_slot: Arc<SettingsResultSlot>,
    ai_results: Arc<Mutex<Vec<AiDonePayload>>>,
    toast_queue: Arc<Mutex<Option<(String, u32)>>>,
    commit_lock: Arc<Mutex<()>>,
    commit_seq: Arc<AtomicU64>,
    target_hwnd: HWND,
    target_focus_hwnd: HWND,
    target_proc_name: String,
    last_state_str: String,
    edit_entered_at: Instant,
}

fn weasel_style_mtime(paths: &RimePaths) -> f64 {
    if let Some(rime_dir) = paths.lua_dir.parent() {
        let m1 = file_mtime_secs(&rime_dir.join("build").join("weasel.yaml"));
        let m2 = file_mtime_secs(&rime_dir.join("weasel.custom.yaml"));
        m1.max(m2)
    } else {
        0.0
    }
}

impl AppController {
    fn new(paths: RimePaths) -> Self {
        let cfg = load_config(&paths.config_path);
        let cfg_mtime = file_mtime_secs(&paths.config_path);
        let weasel_yaml_mtime = weasel_style_mtime(&paths);
        let weasel_style = paths.lua_dir.parent().and_then(load_weasel_style);
        let ai_client = AiClient::new();
        let watcher = QueueReader::new(paths.queue_path.clone());
        let float_win = FloatingWindow::create(paths.caret_path.clone(), &cfg, weasel_style);

        // Prewarm configured check model connection on startup
        let p = resolve_provider(&cfg, "check", None, None);
        if !p.api_base.is_empty() && (!p.resolved_api_key.is_empty() || p.is_local) {
            ai_client.prewarm(&p.api_base);
        }

        Self {
            paths,
            cfg,
            cfg_mtime,
            weasel_yaml_mtime,
            ai_client,
            watcher,
            state: BufferState::default(),
            float_win,
            settings_hwnd: null_mut(),
            settings_slot: SettingsResultSlot::new(),
            ai_results: Arc::new(Mutex::new(Vec::new())),
            toast_queue: Arc::new(Mutex::new(None)),
            commit_lock: Arc::new(Mutex::new(())),
            commit_seq: Arc::new(AtomicU64::new(0)),
            target_hwnd: null_mut(),
            target_focus_hwnd: null_mut(),
            target_proc_name: String::new(),
            last_state_str: String::new(),
            edit_entered_at: Instant::now(),
        }
    }

    fn write_state(&mut self, force: bool) {
        let is_excl = self.state.draft_editing || self.cfg.is_process_excluded(&self.target_proc_name);
        let has_buf = self.state.has_buf();
        let has_pend = self.state.has_pend();
        let s = format!(
            "pass={} buf={} pend={}",
            if is_excl { 1 } else { 0 },
            if has_buf { 1 } else { 0 },
            if has_pend { 1 } else { 0 }
        );
        if force || s != self.last_state_str {
            self.last_state_str = s;
            write_state_file(&self.paths.state_path, is_excl, has_buf, has_pend);
        }
    }

    fn sync_ui(&mut self) {
        self.float_win.target_hwnd = self.target_hwnd;
        self.float_win.target_focus_hwnd = self.target_focus_hwnd;
        let snap = self.state.render_snapshot();
        self.float_win.update_snapshot(snap, &self.cfg);
        self.write_state(false);
    }

    fn show_toast(&mut self, msg: String, ms: u32) {
        self.state.toast_msg = Some(msg);
        self.sync_ui();
        unsafe {
            SetTimer(self.float_win.hwnd, TIMER_TOAST_ID, ms.max(300), None);
        }
    }

    fn execute_actions(&mut self, actions: Vec<BufferAction>) {
        let mut need_sync = true;
        for act in actions {
            match act {
                BufferAction::Prewarm => {
                    let p = resolve_provider(&self.cfg, "check", None, None);
                    if !p.api_base.is_empty() && (!p.resolved_api_key.is_empty() || p.is_local) {
                        self.ai_client.prewarm(&p.api_base);
                    }
                }
                BufferAction::ScheduleAutoCheck => unsafe {
                    KillTimer(self.float_win.hwnd, TIMER_AUTO_CHECK_ID);
                    SetTimer(self.float_win.hwnd, TIMER_AUTO_CHECK_ID, 200, None);
                },
                BufferAction::TriggerAi {
                    gen,
                    snapshot,
                    pinyin,
                    task,
                    ..
                } => {
                    self.spawn_ai_worker(gen, snapshot, pinyin, task);
                }
                BufferAction::CommitText(text) => {
                    self.commit_text_to_target(text);
                }
                BufferAction::EnterEdit => {
                    self.enter_draft_edit();
                }
                BufferAction::OpenSettings => {
                    self.open_settings();
                    need_sync = false;
                }
                BufferAction::Hide => {
                    unsafe {
                        KillTimer(self.float_win.hwnd, TIMER_AUTO_CHECK_ID);
                    }
                    self.state.draft_editing = false;
                    self.float_win.hide();
                    self.write_state(true);
                    need_sync = false;
                }
            }
        }
        if need_sync {
            self.sync_ui();
        }
    }

    fn spawn_ai_worker(&self, gen: u64, snapshot: String, pinyin: String, task: String) {
        let client = self.ai_client.clone();
        let cfg = self.cfg.clone();
        let out_q = self.ai_results.clone();
        let hwnd = self.float_win.hwnd as usize;
        thread::spawn(move || {
            let py_opt = (!pinyin.is_empty()).then_some(pinyin.as_str());
            let res = client.call_ai_with_pinyin(&snapshot, py_opt, &cfg, &task, None, None);
            if let Ok(mut g) = out_q.lock() {
                g.push(AiDonePayload {
                    gen,
                    snapshot,
                    task,
                    res,
                });
            }
            unsafe {
                PostMessageW(hwnd as HWND, WM_APP_AI_DONE, 0, 0);
            }
        });
    }

    fn capture_target_before_focus(&mut self) {
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() || fg == self.float_win.hwnd || fg == self.settings_hwnd {
            return;
        }
        let (_, pname) = get_hwnd_process_info(fg);
        let pl = pname.to_ascii_lowercase();
        if pl != "ai_buffer_daemon.exe" && pl != "pythonw.exe" && pl != "python.exe" {
            self.target_hwnd = fg;
            self.target_proc_name = pname;
            let fchild = get_focused_child_hwnd(fg);
            if !fchild.is_null() {
                self.target_focus_hwnd = fchild;
            }
        }
    }

    fn enter_draft_edit(&mut self) {
        if self.state.buffer_text.is_empty() {
            return;
        }
        self.capture_target_before_focus();
        self.state.draft_editing = true;
        self.edit_entered_at = Instant::now();
        self.write_state(true);
        let txt = self.state.buffer_text.clone();
        self.sync_ui();
        self.float_win.enter_edit_mode(&txt);
    }

    fn exit_draft_edit(&mut self, restore_target: bool, sync_text: bool) {
        if !self.state.draft_editing {
            return;
        }
        if sync_text {
            self.state.buffer_text = self.float_win.get_edit_text();
        }
        self.state.draft_editing = false;
        self.float_win.exit_edit_mode(restore_target);
        self.write_state(true);
        self.sync_ui();
    }

    fn commit_text_to_target(&mut self, text: String) {
        let was_draft_editing = self.state.draft_editing;
        if was_draft_editing {
            self.state.draft_editing = false;
            self.float_win.exit_edit_mode(false);
        } else {
            // Capture the live foreground window right before committing so we never
            // rely on a 120ms-stale target_hwnd when switching apps or Excel cells.
            self.capture_target_before_focus();
        }
        self.float_win.hide();
        self.write_state(true);

        let hwnd = self.target_hwnd as usize;
        let fhwnd = self.target_focus_hwnd as usize;
        let cfg = self.cfg.clone();
        let toast_q = self.toast_queue.clone();
        let own_hwnd = self.float_win.hwnd as usize;
        let log_path = self.paths.log_path.clone();
        let commit_lock = self.commit_lock.clone();
        let commit_seq = self.commit_seq.clone();
        let my_seq = commit_seq.fetch_add(1, Ordering::SeqCst) + 1;

        thread::spawn(move || {
            if text.is_empty() {
                return;
            }
            let h = hwnd as HWND;
            let fh = fhwnd as HWND;
            let own_h = own_hwnd as HWND;

            // Serialize all commits so rapid back-to-back cell entries never race on
            // the clipboard or SendInput.
            let guard = match commit_lock.lock() {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };

            let (pid, pname) = get_hwnd_process_info(h);
            let pname_lower = pname.to_ascii_lowercase();
            let is_office_sheet = matches!(
                pname_lower.as_str(),
                "excel.exe" | "et.exe" | "wps.exe" | "winword.exe" | "powerpnt.exe"
            );
            let self_pid = unsafe { GetCurrentProcessId() };
            if is_process_elevated(pid) && !is_process_elevated(self_pid) {
                let _ = set_clipboard_text_with_owner(own_h, &text);
                if let Ok(mut g) = toast_q.lock() {
                    *g = Some((format!("目标({pname})为管理员权限，已复制到剪贴板"), 2200));
                }
                unsafe {
                    PostMessageW(own_h, WM_APP_TOAST, 0, 0);
                }
                drop(guard);
                return;
            }

            // Only steal/restore focus when we actually moved focus (draft editing) or
            // target is not currently foreground. Calling AttachThreadInput + SetFocus on
            // an already-focused Excel window disrupts in-cell editing (EXCEL6 vs EXCEL7).
            let live_fg = unsafe { GetForegroundWindow() };
            let need_refocus = was_draft_editing || (!h.is_null() && live_fg != h);
            if need_refocus {
                focus_window(h, fh);
                thread::sleep(Duration::from_millis(cfg.auto_paste_delay_ms.max(40)));
            } else {
                thread::sleep(Duration::from_millis(cfg.auto_paste_delay_ms.clamp(15, 35)));
            }

            // Wait until Space / Shift / Alt / Win are released so Ctrl+V is never turned
            // into Ctrl+Shift+V / Ctrl+Alt+V / Ctrl+Space inside Excel.
            wait_keys_released(180);

            if cfg.commit_method == "unicode" {
                send_unicode_text(&text);
                drop(guard);
                return;
            }

            let old_clip = if cfg.restore_clipboard {
                get_clipboard_text(own_h)
            } else {
                None
            };

            let mut set_res = set_clipboard_text_with_owner(own_h, &text);
            if set_res.is_err() && is_office_sheet {
                // Excel/Office occasionally holds clipboard locks briefly during CutCopyMode;
                // wait once more and retry before giving up.
                thread::sleep(Duration::from_millis(120));
                set_res = set_clipboard_text_with_owner(own_h, &text);
            }

            match set_res {
                Ok(clip_seq) => {
                    thread::sleep(Duration::from_millis(25));
                    send_ctrl_v();
                    // Keep commit_lock briefly so a rapid next commit won't overwrite
                    // the clipboard before the target app finishes reading Ctrl+V.
                    thread::sleep(Duration::from_millis(if is_office_sheet { 60 } else { 30 }));
                    drop(guard);

                    if cfg.restore_clipboard {
                        if let Some(old) = old_clip {
                            let restore_ms = if is_office_sheet {
                                cfg.clipboard_restore_delay_ms.max(500)
                            } else {
                                cfg.clipboard_restore_delay_ms.max(250)
                            };
                            thread::sleep(Duration::from_millis(restore_ms));
                            // Only restore if no newer commit happened and the user hasn't
                            // copied anything else to the clipboard in the meantime.
                            if commit_seq.load(Ordering::SeqCst) == my_seq
                                && get_clipboard_sequence_number() == clip_seq
                            {
                                let _ = set_clipboard_text_with_owner(own_h, &old);
                            }
                        }
                    }
                }
                Err(err_code) => {
                    log_msg(
                        &log_path,
                        &format!(
                            "commit clipboard failed err={err_code} proc={pname} chars={}",
                            text.chars().count()
                        ),
                    );
                    if is_office_sheet {
                        // In Excel Ready mode (EXCEL7), KEYEVENTF_UNICODE is silently dropped,
                        // so notify the user instead of silently losing text.
                        if let Ok(mut g) = toast_q.lock() {
                            *g = Some(("剪贴板被占用，提交失败，请重试".to_string(), 2000));
                        }
                        unsafe {
                            PostMessageW(own_h, WM_APP_TOAST, 0, 0);
                        }
                    } else {
                        send_unicode_text(&text);
                    }
                    drop(guard);
                }
            }
        });
    }

    fn open_settings(&mut self) {
        self.settings_hwnd = open_settings_window(
            self.settings_hwnd,
            self.float_win.hwnd,
            self.paths.config_path.clone(),
            self.ai_client.clone(),
            &self.cfg,
            self.settings_slot.clone(),
        );
    }

    fn on_tick(&mut self) {
        let events = self.watcher.poll_events();
        for ev in events {
            let acts = self.state.handle_event(&self.cfg, ev);
            self.execute_actions(acts);
        }
        self.float_win.check_fresh_caret_snap(&self.cfg);
    }

    fn on_poll_foreground(&mut self) {
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_null() && fg != self.float_win.hwnd && fg != self.settings_hwnd {
            if self.state.draft_editing && self.edit_entered_at.elapsed().as_secs_f64() >= 0.6 {
                self.exit_draft_edit(false, true);
            }
            let (_, pname) = get_hwnd_process_info(fg);
            let pl = pname.to_ascii_lowercase();
            if !pl.is_empty() && pl != "ai_buffer_daemon.exe" && pl != "pythonw.exe" && pl != "python.exe" {
                if !self.target_hwnd.is_null() && self.target_hwnd != fg {
                    self.float_win.on_target_window_changed(now_unix_secs());
                }
                self.target_hwnd = fg;
                self.target_proc_name = pname;
                let fchild = get_focused_child_hwnd(fg);
                if !fchild.is_null() {
                    self.target_focus_hwnd = fchild;
                }
            }
        }

        // Hot-reload config if edited externally
        let mt = file_mtime_secs(&self.paths.config_path);
        if mt > self.cfg_mtime && mt > 0.0 {
            self.cfg_mtime = mt;
            self.cfg = load_config(&self.paths.config_path);
            let ws = self.paths.lua_dir.parent().and_then(load_weasel_style);
            self.float_win.apply_appearance(&self.cfg, ws);
            log_msg(&self.paths.log_path, "config hot-reloaded");
        }

        // Hot-reload Weasel candidate style when build\weasel.yaml / weasel.custom.yaml changes
        let wmt = weasel_style_mtime(&self.paths);
        if wmt > self.weasel_yaml_mtime && wmt > 0.0 {
            self.weasel_yaml_mtime = wmt;
            if self.cfg.follow_weasel_style {
                let ws = self.paths.lua_dir.parent().and_then(load_weasel_style);
                self.float_win.apply_appearance(&self.cfg, ws);
                log_msg(&self.paths.log_path, "weasel style hot-reloaded");
            }
        }

        self.write_state(false);
    }

    fn on_ui_action(&mut self, act: usize) {
        match act {
            ACT_EDIT => {
                if self.state.draft_editing {
                    self.exit_draft_edit(true, true);
                } else {
                    self.enter_draft_edit();
                }
            }
            ACT_CHECK => {
                if self.state.draft_editing {
                    self.exit_draft_edit(false, true);
                }
                if let Some(a) = self.state.start_ai(&self.cfg, "check", false, false) {
                    self.execute_actions(vec![a]);
                }
            }
            ACT_POLISH => {
                if self.state.draft_editing {
                    self.exit_draft_edit(false, true);
                }
                if let Some(a) = self.state.start_ai(&self.cfg, "polish", false, false) {
                    self.execute_actions(vec![a]);
                }
            }
            ACT_COMMIT => {
                if self.state.draft_editing {
                    self.exit_draft_edit(false, true);
                }
                if let Some(a) = self.state.commit_raw_now() {
                    self.execute_actions(vec![a]);
                }
            }
            ACT_CLEAR => {
                if self.state.draft_editing {
                    self.exit_draft_edit(false, false);
                }
                self.state.clear_buffer();
                self.execute_actions(vec![BufferAction::Hide]);
            }
            ACT_SETTINGS => {
                self.open_settings();
            }
            ACT_THEME_WEASEL => {
                self.cfg.follow_weasel_style = true;
                let _ = save_config(&self.paths.config_path, &self.cfg);
                self.cfg_mtime = file_mtime_secs(&self.paths.config_path);
                let ws = self.paths.lua_dir.parent().and_then(load_weasel_style);
                self.float_win.apply_appearance(&self.cfg, ws);
            }
            ACT_THEME_DARK | ACT_THEME_BLACK | ACT_THEME_LIGHT => {
                let tk = match act {
                    ACT_THEME_BLACK => "black",
                    ACT_THEME_LIGHT => "light",
                    _ => "dark",
                };
                self.cfg.follow_weasel_style = false;
                self.cfg.theme = tk.to_string();
                let _ = save_config(&self.paths.config_path, &self.cfg);
                self.cfg_mtime = file_mtime_secs(&self.paths.config_path);
                self.float_win.apply_theme(tk);
            }
            ACT_OPEN_JSON => {
                open_file_in_shell(&self.paths.config_path);
            }
            ACT_QUIT => {
                self.float_win.remove_tray_icon();
                write_state_file(&self.paths.state_path, false, false, false);
                unsafe {
                    PostQuitMessage(0);
                }
            }
            99 => {
                // Double-click reset follow caret
                self.float_win.position_window(&self.cfg, true);
            }
            _ => {}
        }
    }
}

fn run_settings_only(paths: RimePaths) {
    let cfg = load_config(&paths.config_path);
    let ai_client = AiClient::new();
    let slot = SettingsResultSlot::new();
    let hwnd = open_settings_window(
        null_mut(),
        null_mut(),
        paths.config_path.clone(),
        ai_client,
        &cfg,
        slot,
    );
    if hwnd.is_null() {
        return;
    }
    let mut msg: MSG = unsafe { zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(hwnd) } == 0 {
            break;
        }
    }
}

fn main() {
    enable_per_monitor_dpi();
    let paths = RimePaths::discover();
    let settings_only_arg = std::env::args().any(|a| a == "--settings-only");
    if settings_only_arg {
        run_settings_only(paths);
        return;
    }
    let open_settings_arg = std::env::args().any(|a| a == "--settings");

    let _mutex = match acquire_single_instance_mutex("Local\\RimeAIBufferDaemonRustMutex") {
        Some(h) => h,
        None => {
            if open_settings_arg {
                if let Ok(mut f) = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&paths.queue_path)
                {
                    let _ = writeln!(f, "{{\"op\":\"settings\"}}");
                }
            }
            return;
        }
    };

    // Write PID file
    let pid = unsafe { GetCurrentProcessId() };
    let _ = fs::write(&paths.pid_path, format!("{pid}\n"));
    log_msg(&paths.log_path, "AI Buffer Daemon (Rust native) started");

    let mut app = AppController::new(paths);
    app.write_state(true);

    let main_hwnd = app.float_win.hwnd;
    unsafe {
        SetTimer(main_hwnd, TIMER_TICK_ID, 25, None);
        SetTimer(main_hwnd, TIMER_POLL_ID, 120, None);
    }

    if open_settings_arg {
        app.open_settings();
    }

    let mut msg: MSG = unsafe { zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        if msg.hwnd == main_hwnd {
            match msg.message {
                WM_TIMER => match msg.wParam {
                    TIMER_TICK_ID => {
                        app.on_tick();
                        continue;
                    }
                    TIMER_POLL_ID => {
                        app.on_poll_foreground();
                        continue;
                    }
                    TIMER_AUTO_CHECK_ID => {
                        unsafe {
                            KillTimer(main_hwnd, TIMER_AUTO_CHECK_ID);
                        }
                        if let Some(a) = app.state.fire_auto_check(&app.cfg) {
                            app.execute_actions(vec![a]);
                        }
                        continue;
                    }
                    TIMER_TOAST_ID => {
                        unsafe {
                            KillTimer(main_hwnd, TIMER_TOAST_ID);
                        }
                        app.state.toast_msg = None;
                        app.sync_ui();
                        continue;
                    }
                    _ => {}
                },
                WM_APP_AI_DONE => {
                    let payloads: Vec<AiDonePayload> = app
                        .ai_results
                        .lock()
                        .map(|mut g| std::mem::take(&mut *g))
                        .unwrap_or_default();
                    for p in payloads {
                        let acts = app.state.on_ai_done(
                            &app.cfg,
                            p.gen,
                            &p.snapshot,
                            &p.task,
                            p.res,
                        );
                        app.execute_actions(acts);
                    }
                    continue;
                }
                WM_APP_TOAST => {
                    let item = app.toast_queue.lock().ok().and_then(|mut g| g.take());
                    if let Some((txt, ms)) = item {
                        app.show_toast(txt, ms);
                    }
                    continue;
                }
                WM_APP_UI_ACTION => {
                    app.on_ui_action(msg.wParam);
                    continue;
                }
                WM_APP_EDIT_COMMIT => {
                    app.exit_draft_edit(false, true);
                    if app.cfg.buffered_enter_action == "check"
                        && BufferState::has_enough_chars(&app.cfg, &app.state.buffer_text)
                    {
                        if let Some(a) = app.state.start_ai(&app.cfg, "check", false, true) {
                            app.execute_actions(vec![a]);
                        }
                    } else if let Some(a) = app.state.commit_raw_now() {
                        app.execute_actions(vec![a]);
                    }
                    continue;
                }
                WM_APP_EDIT_CHECK => {
                    app.exit_draft_edit(false, true);
                    if let Some(a) = app.state.start_ai(&app.cfg, "check", false, false) {
                        app.execute_actions(vec![a]);
                    }
                    continue;
                }
                WM_APP_EDIT_ESCAPE => {
                    app.exit_draft_edit(true, true);
                    continue;
                }
                WM_APP_EDIT_CHANGED => {
                    if app.state.draft_editing {
                        let new_txt = app.float_win.get_edit_text();
                        if new_txt != app.state.buffer_text {
                            app.state.buffer_text = new_txt;
                            app.sync_ui();
                        }
                    }
                    continue;
                }
                WM_APP_EDIT_FOCUS_OUT => {
                    if app.state.draft_editing && app.edit_entered_at.elapsed().as_secs_f64() >= 0.5 {
                        let fg = unsafe { GetForegroundWindow() };
                        if fg != main_hwnd {
                            app.exit_draft_edit(false, true);
                        }
                    }
                    continue;
                }
                WM_APP_SETTINGS_THEME_PREVIEW => {
                    let th = app
                        .settings_slot
                        .preview_theme
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .unwrap_or_else(|| app.cfg.theme.clone());
                    app.float_win.apply_theme(&th);
                    continue;
                }
                WM_APP_SETTINGS_SAVED => {
                    let saved = app
                        .settings_slot
                        .saved_cfg
                        .lock()
                        .ok()
                        .and_then(|mut g| g.take());
                    if let Some(new_cfg) = saved {
                        app.cfg = new_cfg;
                        app.cfg_mtime = file_mtime_secs(&app.paths.config_path);
                        let ws = app.paths.lua_dir.parent().and_then(load_weasel_style);
                        app.float_win.apply_appearance(&app.cfg, ws);
                        let p = resolve_provider(&app.cfg, "check", None, None);
                        if !p.api_base.is_empty()
                            && (!p.resolved_api_key.is_empty() || p.is_local)
                        {
                            app.ai_client.prewarm(&p.api_base);
                        }
                        app.show_toast("✅ AI 设置已保存".to_string(), 1000);
                    }
                    continue;
                }
                WM_APP_SETTINGS_CLOSED => {
                    app.settings_hwnd = null_mut();
                    continue;
                }
                _ => {}
            }
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    app.float_win.remove_tray_icon();
    write_state_file(&app.paths.state_path, false, false, false);
}
