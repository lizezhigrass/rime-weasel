use serde_json::Value;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct RimePaths {
    pub lua_dir: PathBuf,
    pub config_path: PathBuf,
    pub queue_path: PathBuf,
    pub state_path: PathBuf,
    pub caret_path: PathBuf,
    pub pid_path: PathBuf,
    pub log_path: PathBuf,
}

impl RimePaths {
    pub fn discover() -> Self {
        let lua_dir = Self::find_lua_dir();
        Self::from_dir(lua_dir)
    }

    pub fn from_dir(lua_dir: PathBuf) -> Self {
        Self {
            config_path: lua_dir.join("ai_buffer_config.json"),
            queue_path: lua_dir.join("ai_buffer_queue.jsonl"),
            state_path: lua_dir.join("ai_buffer_state.txt"),
            caret_path: lua_dir.join("ai_buffer_caret.txt"),
            pid_path: lua_dir.join("ai_buffer_daemon.pid"),
            log_path: lua_dir.join("ai_buffer_daemon.log"),
            lua_dir,
        }
    }

    fn find_lua_dir() -> PathBuf {
        if let Ok(env_dir) = std::env::var("AI_BUFFER_LUA_DIR") {
            if !env_dir.trim().is_empty() {
                return PathBuf::from(env_dir.trim());
            }
        }
        // Prefer exe's own directory if placed right inside Rime/lua/
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                if dir.join("ai_buffer.lua").exists() || dir.join("ai_buffer_config.json").exists() {
                    return dir.to_path_buf();
                }
            }
        }
        #[cfg(windows)]
        {
            if let Ok(appdata) = std::env::var("APPDATA") {
                return PathBuf::from(appdata).join("Rime").join("lua");
            }
        }
        #[cfg(not(windows))]
        {
            if let Ok(home) = std::env::var("HOME") {
                return PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("fcitx5")
                    .join("rime")
                    .join("lua");
            }
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

#[derive(Debug, Clone)]
pub struct CandidateItem {
    pub text: String,
    pub comment: String,
}

#[derive(Debug, Clone)]
pub enum IpcEvent {
    Preedit {
        text: String,
        cands: Vec<CandidateItem>,
        sel: usize,
        page: usize,
        has_next: bool,
    },
    Append {
        text: String,
        auto_check: bool,
    },
    Backspace,
    BackspaceWord,
    BufSpace,
    BufEnter,
    BufTab,
    BufShiftTab,
    Enter,
    Edit,
    Check,
    DeepCheck,
    Polish,
    AiAccept,
    AiSkip,
    AiAcceptAll,
    AiTogglePolish,
    AiPrev,
    AiNext,
    CommitRaw,
    Clear,
    Toggle {
        enabled: bool,
    },
    Settings,
}

pub fn parse_ipc_line(line: &str) -> Option<IpcEvent> {
    let clean = line.trim_start_matches('\u{feff}').trim();
    if clean.is_empty() {
        return None;
    }
    let val: Value = serde_json::from_str(clean).ok()?;
    let op = val.get("op")?.as_str()?;
    match op {
        "preedit" => {
            let text = val
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mut cands = Vec::new();
            if let Some(arr) = val.get("cands").and_then(|v| v.as_array()) {
                for item in arr {
                    if let Some(obj) = item.as_object() {
                        cands.push(CandidateItem {
                            text: obj
                                .get("t")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            comment: obj
                                .get("c")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                        });
                    } else if let Some(s) = item.as_str() {
                        cands.push(CandidateItem {
                            text: s.to_string(),
                            comment: String::new(),
                        });
                    }
                }
            }
            let sel = val.get("sel").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let page = val.get("page").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let has_next = val
                .get("has_next")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            Some(IpcEvent::Preedit {
                text,
                cands,
                sel,
                page,
                has_next,
            })
        }
        "append" => Some(IpcEvent::Append {
            text: val
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            auto_check: val
                .get("auto_check")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }),
        "backspace" => Some(IpcEvent::Backspace),
        "backspace_word" => Some(IpcEvent::BackspaceWord),
        "buf_space" => Some(IpcEvent::BufSpace),
        "buf_enter" => Some(IpcEvent::BufEnter),
        "buf_tab" => Some(IpcEvent::BufTab),
        "buf_shift_tab" => Some(IpcEvent::BufShiftTab),
        "enter" => Some(IpcEvent::Enter),
        "edit" => Some(IpcEvent::Edit),
        "check" => Some(IpcEvent::Check),
        "deep_check" => Some(IpcEvent::DeepCheck),
        "polish" => Some(IpcEvent::Polish),
        "ai_accept" => Some(IpcEvent::AiAccept),
        "ai_skip" => Some(IpcEvent::AiSkip),
        "ai_accept_all" => Some(IpcEvent::AiAcceptAll),
        "ai_toggle_polish" => Some(IpcEvent::AiTogglePolish),
        "ai_prev" => Some(IpcEvent::AiPrev),
        "ai_next" => Some(IpcEvent::AiNext),
        "commit_raw" => Some(IpcEvent::CommitRaw),
        "clear" => Some(IpcEvent::Clear),
        "toggle" => Some(IpcEvent::Toggle {
            enabled: val.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
        }),
        "settings" => Some(IpcEvent::Settings),
        _ => None,
    }
}

pub struct QueueReader {
    path: PathBuf,
    offset: u64,
}

impl QueueReader {
    pub fn new(path: PathBuf) -> Self {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let offset = if path.exists() {
            fs::metadata(&path).map(|m| m.len()).unwrap_or(0)
        } else {
            let _ = fs::write(&path, b"");
            0
        };
        Self { path, offset }
    }

    pub fn poll_events(&mut self) -> Vec<IpcEvent> {
        let mut out = Vec::new();
        let Ok(meta) = fs::metadata(&self.path) else {
            return out;
        };
        let size = meta.len();
        if size < self.offset {
            self.offset = 0;
        }
        if size == self.offset {
            return out;
        }
        let Ok(mut f) = File::open(&self.path) else {
            return out;
        };
        if f.seek(SeekFrom::Start(self.offset)).is_err() {
            return out;
        }
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_err() {
            return out;
        }
        self.offset += buf.len() as u64;
        let text = String::from_utf8_lossy(&buf);
        for line in text.lines() {
            if let Some(ev) = parse_ipc_line(line) {
                out.push(ev);
            }
        }
        out
    }
}

pub fn write_state_file(path: &Path, pass: bool, has_buf: bool, has_pend: bool) {
    let state_str = format!(
        "pass={} buf={} pend={}\n",
        if pass { 1 } else { 0 },
        if has_buf { 1 } else { 0 },
        if has_pend { 1 } else { 0 }
    );
    let tmp = path.with_extension("txt.tmp");
    if fs::write(&tmp, state_str.as_bytes()).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

pub fn file_mtime_secs(path: &Path) -> f64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs_f64()
}

pub fn read_caret_rect(
    path: &Path,
    max_age_sec: f64,
    min_mtime: f64,
) -> Option<(i32, i32, i32, i32)> {
    if !path.exists() {
        return None;
    }
    let mt = file_mtime_secs(path);
    if mt <= 0.0 {
        return None;
    }
    if now_unix_secs() - mt > max_age_sec {
        return None;
    }
    if min_mtime > 0.0 && mt < min_mtime {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    let line = raw.lines().next()?.trim_start_matches('\u{feff}').trim();
    let parts: Vec<i32> = line
        .split(',')
        .filter_map(|p| p.trim().parse::<i32>().ok())
        .collect();
    if parts.len() == 4 && (parts[2] > parts[0] || parts[3] > parts[1]) {
        Some((parts[0], parts[1], parts[2], parts[3]))
    } else {
        None
    }
}

pub fn log_msg(log_path: &Path, msg: &str) {
    let secs = now_unix_secs() as u64;
    let line = format!("[{secs}] {msg}\n");
    let truncate = fs::metadata(log_path)
        .map(|m| m.len() > 256 * 1024)
        .unwrap_or(false);
    if truncate {
        let _ = fs::write(log_path, line.as_bytes());
    } else if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = f.write_all(line.as_bytes());
    }
}
