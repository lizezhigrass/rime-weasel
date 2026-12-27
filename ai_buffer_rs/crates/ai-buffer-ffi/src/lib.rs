use ai_buffer_core::ai::{AiClient, AiResult};
use ai_buffer_core::config::{load_config, resolve_provider, Config};
use ai_buffer_core::ipc::{file_mtime_secs, log_msg, IpcEvent, RimePaths};
use ai_buffer_core::state::{BufferAction, BufferState, SpanStyle, StatusTone};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub type AiSpanCallback = extern "C" fn(text_utf8: *const c_char, style: c_int, userdata: *mut c_void);
pub type AiWakeupCallback = extern "C" fn(userdata: *mut c_void);

struct AiDoneItem {
    gen: u64,
    snapshot: String,
    task: String,
    res: Result<AiResult, String>,
}

struct SharedWakeup {
    #[cfg(target_os = "linux")]
    efd: c_int,
    wakeup_cb: Mutex<Option<(AiWakeupCallback, usize)>>,
    ai_done: Mutex<Vec<AiDoneItem>>,
    auto_check_gen: Mutex<u64>,
    auto_check_due: Mutex<bool>,
}

impl SharedWakeup {
    fn new() -> Self {
        #[cfg(target_os = "linux")]
        let efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        Self {
            #[cfg(target_os = "linux")]
            efd,
            wakeup_cb: Mutex::new(None),
            ai_done: Mutex::new(Vec::new()),
            auto_check_gen: Mutex::new(0),
            auto_check_due: Mutex::new(false),
        }
    }

    fn signal(&self) {
        #[cfg(target_os = "linux")]
        if self.efd >= 0 {
            let val: u64 = 1;
            unsafe {
                libc::write(self.efd, &val as *const u64 as *const c_void, 8);
            }
        }
        let cb_opt = self.wakeup_cb.lock().ok().and_then(|g| *g);
        if let Some((cb, ud)) = cb_opt {
            cb(ud as *mut c_void);
        }
    }

    fn drain_fd(&self) {
        #[cfg(target_os = "linux")]
        if self.efd >= 0 {
            let mut val: u64 = 0;
            unsafe {
                let _ = libc::read(self.efd, &mut val as *mut u64 as *mut c_void, 8);
            }
        }
    }
}

impl Drop for SharedWakeup {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if self.efd >= 0 {
            unsafe {
                libc::close(self.efd);
            }
        }
    }
}

pub struct AiBufferHandle {
    paths: RimePaths,
    cfg: Config,
    cfg_mtime: f64,
    last_cfg_check: Instant,
    ai_client: AiClient,
    state: BufferState,
    shared: Arc<SharedWakeup>,
    pending_commit: Option<String>,
}

impl AiBufferHandle {
    fn new(lua_dir: PathBuf) -> Self {
        let paths = RimePaths::from_dir(lua_dir);
        let cfg = load_config(&paths.config_path);
        let cfg_mtime = file_mtime_secs(&paths.config_path);
        let ai_client = AiClient::new();

        let p = resolve_provider(&cfg, "check", None, None);
        if !p.api_base.is_empty() && (!p.resolved_api_key.is_empty() || p.is_local) {
            ai_client.prewarm(&p.api_base);
        }
        #[cfg(windows)]
        log_msg(&paths.log_path, "ai_buffer_ffi initialized (Windows native Weasel)");
        #[cfg(not(windows))]
        log_msg(&paths.log_path, "ai_buffer_ffi initialized (Linux native fcitx5-rime)");

        Self {
            paths,
            cfg,
            cfg_mtime,
            last_cfg_check: Instant::now(),
            ai_client,
            state: BufferState::default(),
            shared: Arc::new(SharedWakeup::new()),
            pending_commit: None,
        }
    }

    fn maybe_hot_reload(&mut self) {
        if self.last_cfg_check.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_cfg_check = Instant::now();
        let mt = file_mtime_secs(&self.paths.config_path);
        if mt > self.cfg_mtime && mt > 0.0 {
            self.cfg_mtime = mt;
            self.cfg = load_config(&self.paths.config_path);
            log_msg(&self.paths.log_path, "config hot-reloaded in ai_buffer_ffi");
        }
    }

    fn exec_actions(&mut self, actions: Vec<BufferAction>) {
        for act in actions {
            match act {
                BufferAction::Prewarm => {
                    let p = resolve_provider(&self.cfg, "check", None, None);
                    if !p.api_base.is_empty() && (!p.resolved_api_key.is_empty() || p.is_local) {
                        self.ai_client.prewarm(&p.api_base);
                    }
                }
                BufferAction::ScheduleAutoCheck => {
                    // Start auto-check immediately instead of waiting on a client poll
                    // round-trip to fire the debounce timer; if already busy, mark
                    // recheck_pending so it runs right after the in-flight check ends.
                    if let Some(a) = self.state.fire_auto_check(&self.cfg) {
                        self.exec_actions(vec![a]);
                    }
                }
                BufferAction::TriggerAi {
                    gen,
                    snapshot,
                    pinyin,
                    task,
                    is_auto,
                } => {
                    log_msg(
                        &self.paths.log_path,
                        &format!(
                            "ai_start task={task} auto={is_auto} chars={} has_py={}",
                            snapshot.chars().count(),
                            !pinyin.is_empty()
                        ),
                    );
                    let client = self.ai_client.clone();
                    let cfg = self.cfg.clone();
                    let shared = self.shared.clone();
                    let log_p = self.paths.log_path.clone();
                    thread::spawn(move || {
                        let py_opt = (!pinyin.is_empty()).then_some(pinyin.as_str());
                        let res = client.call_ai_with_pinyin(&snapshot, py_opt, &cfg, &task, None, None);
                        match &res {
                            Ok(r) => log_msg(
                                &log_p,
                                &format!(
                                    "ai_done task={task} issues={} ms={} mock={} model={}",
                                    r.issues.len(),
                                    r.latency_ms,
                                    r.used_mock,
                                    r.model_label
                                ),
                            ),
                            Err(e) => log_msg(&log_p, &format!("ai_err task={task} err={e}")),
                        }
                        if let Ok(mut q) = shared.ai_done.lock() {
                            q.push(AiDoneItem {
                                gen,
                                snapshot,
                                task,
                                res,
                            });
                        }
                        shared.signal();
                    });
                }
                BufferAction::CommitText(txt) => {
                    if let Some(ref mut prev) = self.pending_commit {
                        prev.push_str(&txt);
                    } else {
                        self.pending_commit = Some(txt);
                    }
                }
                BufferAction::Hide => {
                    // Cancel any pending debounce timer
                    if let Ok(mut g) = self.shared.auto_check_gen.lock() {
                        *g += 1;
                    }
                }
                BufferAction::EnterEdit | BufferAction::OpenSettings => {}
            }
        }
    }
}

unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    CStr::from_ptr(ptr).to_string_lossy().into_owned()
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_create(lua_dir_utf8: *const c_char) -> *mut AiBufferHandle {
    let dir_s = cstr_to_string(lua_dir_utf8);
    let dir = if dir_s.trim().is_empty() {
        RimePaths::discover().lua_dir
    } else {
        PathBuf::from(dir_s)
    };
    Box::into_raw(Box::new(AiBufferHandle::new(dir)))
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_destroy(h: *mut AiBufferHandle) {
    if !h.is_null() {
        drop(Box::from_raw(h));
    }
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_set_wakeup_callback(
    h: *mut AiBufferHandle,
    cb: Option<AiWakeupCallback>,
    userdata: *mut c_void,
) {
    if h.is_null() {
        return;
    }
    let handle = &*h;
    if let Ok(mut g) = handle.shared.wakeup_cb.lock() {
        *g = cb.map(|f| (f, userdata as usize));
    }
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_is_process_excluded(
    h: *mut AiBufferHandle,
    proc_name_utf8: *const c_char,
) -> bool {
    if h.is_null() {
        return false;
    }
    let handle = &mut *h;
    handle.maybe_hot_reload();
    let name = cstr_to_string(proc_name_utf8);
    handle.cfg.is_process_excluded(&name)
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_set_live_preedit(
    h: *mut AiBufferHandle,
    preedit_utf8: *const c_char,
) {
    if h.is_null() {
        return;
    }
    let handle = &mut *h;
    let raw = cstr_to_string(preedit_utf8);
    let clean = raw.trim_end_matches('\u{2038}').replace('\u{2038}', "|");
    handle.state.live_preedit = clean;
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_wakeup_fd(h: *mut AiBufferHandle) -> c_int {
    if h.is_null() {
        return -1;
    }
    #[cfg(target_os = "linux")]
    {
        let handle = &*h;
        handle.shared.efd
    }
    #[cfg(not(target_os = "linux"))]
    {
        -1
    }
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_drain_wakeup(h: *mut AiBufferHandle) -> bool {
    if h.is_null() {
        return false;
    }
    let handle = &mut *h;
    handle.shared.drain_fd();
    handle.maybe_hot_reload();

    let mut changed = false;

    let due = handle
        .shared
        .auto_check_due
        .lock()
        .map(|mut d| {
            let v = *d;
            *d = false;
            v
        })
        .unwrap_or(false);
    if due {
        if let Some(a) = handle.state.fire_auto_check(&handle.cfg) {
            handle.exec_actions(vec![a]);
            changed = true;
        }
    }

    let items: Vec<AiDoneItem> = handle
        .shared
        .ai_done
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for item in items {
        let acts = handle.state.on_ai_done(
            &handle.cfg,
            item.gen,
            &item.snapshot,
            &item.task,
            item.res,
        );
        handle.exec_actions(acts);
        changed = true;
    }
    changed
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_reload_config(h: *mut AiBufferHandle) {
    if h.is_null() {
        return;
    }
    let handle = &mut *h;
    handle.cfg = load_config(&handle.paths.config_path);
    handle.cfg_mtime = file_mtime_secs(&handle.paths.config_path);
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_append(
    h: *mut AiBufferHandle,
    text_utf8: *const c_char,
    auto_check: bool,
) {
    if h.is_null() {
        return;
    }
    let handle = &mut *h;
    handle.maybe_hot_reload();
    let text = cstr_to_string(text_utf8);
    if text.is_empty() {
        return;
    }
    let acts = handle
        .state
        .handle_event(&handle.cfg, IpcEvent::Append { text, auto_check });
    handle.exec_actions(acts);
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_op(h: *mut AiBufferHandle, op_utf8: *const c_char) {
    if h.is_null() {
        return;
    }
    let handle = &mut *h;
    handle.maybe_hot_reload();
    let op = cstr_to_string(op_utf8);
    let ev = match op.as_str() {
        "backspace" => IpcEvent::Backspace,
        "backspace_word" => IpcEvent::BackspaceWord,
        "buf_space" => IpcEvent::BufSpace,
        "buf_enter" => IpcEvent::BufEnter,
        "buf_tab" => IpcEvent::BufTab,
        "buf_shift_tab" => IpcEvent::BufShiftTab,
        "check" => IpcEvent::Check,
        "deep_check" => IpcEvent::DeepCheck,
        "polish" => IpcEvent::Polish,
        "ai_accept" => IpcEvent::AiAccept,
        "ai_skip" => IpcEvent::AiSkip,
        "ai_accept_all" => IpcEvent::AiAcceptAll,
        "ai_toggle_polish" => IpcEvent::AiTogglePolish,
        "ai_prev" => IpcEvent::AiPrev,
        "ai_next" => IpcEvent::AiNext,
        "commit_raw" => IpcEvent::CommitRaw,
        "clear" => IpcEvent::Clear,
        "toggle_off" => IpcEvent::Toggle { enabled: false },
        _ => return,
    };
    let acts = handle.state.handle_event(&handle.cfg, ev);
    handle.exec_actions(acts);
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_has_buf(h: *mut AiBufferHandle) -> bool {
    if h.is_null() {
        return false;
    }
    let handle = &*h;
    handle.state.has_buf()
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_has_pend(h: *mut AiBufferHandle) -> bool {
    if h.is_null() {
        return false;
    }
    let handle = &*h;
    handle.state.has_pend()
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_is_busy(h: *mut AiBufferHandle) -> bool {
    if h.is_null() {
        return false;
    }
    let handle = &*h;
    handle.state.ai_busy
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_is_visible(h: *mut AiBufferHandle) -> bool {
    if h.is_null() {
        return false;
    }
    let handle = &mut *h;
    handle.state.has_buf() || handle.state.ai_busy
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_take_commit(h: *mut AiBufferHandle) -> *mut c_char {
    if h.is_null() {
        return std::ptr::null_mut();
    }
    let handle = &mut *h;
    let Some(s) = handle.pending_commit.take() else {
        return std::ptr::null_mut();
    };
    CString::new(s)
        .map(|cs| cs.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_free_str(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_emit_panel(
    h: *mut AiBufferHandle,
    cb: AiSpanCallback,
    userdata: *mut c_void,
) {
    if h.is_null() {
        return;
    }
    let handle = &mut *h;
    let snap = handle.state.render_snapshot();

    let emit = |s: &str, style: c_int| {
        if s.is_empty() {
            return;
        }
        if let Ok(cs) = CString::new(s) {
            cb(cs.as_ptr(), style, userdata);
        }
    };

    // Header line: badge + count + active ai_status only (no idle prompt / model clutter)
    let badge_style = match snap.badge_tone {
        StatusTone::Green => 11,
        _ => 10,
    };
    emit(&snap.badge_text, badge_style);
    if !handle.state.buffer_text.is_empty() && !snap.count_text.is_empty() {
        emit(&format!(" {}", snap.count_text), 12);
    }
    if !snap.ai_status_text.is_empty() {
        let st_code = match snap.ai_status_tone {
            StatusTone::Muted => 13,
            StatusTone::Yellow => 14,
            StatusTone::Green => 15,
            StatusTone::Red => 16,
            StatusTone::Accent => 10,
        };
        emit(&format!(" {}", snap.ai_status_text), st_code);
    }

    if !snap.spans.is_empty() {
        emit("\n", 18);
        for sp in &snap.spans {
            let code = match sp.style {
                SpanStyle::Normal => 0,
                SpanStyle::CurArrow => 1,
                SpanStyle::DelCur => 2,
                SpanStyle::AddCur => 3,
                SpanStyle::DelPend => 4,
                SpanStyle::AddPend => 5,
                SpanStyle::Accepted => 6,
                SpanStyle::Preedit => 7,
            };
            emit(&sp.text, code);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn ai_buf_test_model(
    h: *mut AiBufferHandle,
    task_utf8: *const c_char,
) -> *mut c_char {
    if h.is_null() {
        return std::ptr::null_mut();
    }
    let handle = &mut *h;
    handle.cfg = load_config(&handle.paths.config_path);
    let task = cstr_to_string(task_utf8);
    let task_ref = if task.is_empty() { "check" } else { task.as_str() };
    let msg = match handle
        .ai_client
        .call_ai("我明天在次去公司提交做业。", &handle.cfg, task_ref, None, None)
    {
        Ok(r) => format!("成功：{}，检出 {} 条建议", r.model_label, r.issues.len()),
        Err(e) => format!("失败：{e}"),
    };
    CString::new(msg)
        .map(|cs| cs.into_raw())
        .unwrap_or(std::ptr::null_mut())
}
