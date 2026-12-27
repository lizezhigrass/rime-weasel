use crate::win32_util::{
    from_wide, get_monitor_work_area, get_window_dpi, open_file_in_shell, to_wide,
};
use ai_buffer_core::ai::AiClient;
use ai_buffer_core::config::{
    make_profile_id, reasoning_code_from_label, reasoning_label, save_config, Config,
    ModelProfile, PRESETS, REASONING_OPTIONS,
};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::thread;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET,
    DEFAULT_PITCH, FF_SWISS, FW_BOLD, FW_NORMAL, HFONT, OUT_TT_PRECIS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowTextLengthW,
    GetWindowTextW, IsWindow, LoadCursorW, LoadIconW, PostMessageW, PostQuitMessage,
    RegisterClassW, SendMessageW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowTextW, ShowWindow, BM_GETCHECK, BM_SETCHECK,
    BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON, BS_GROUPBOX, BS_PUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL,
    CB_GETLBTEXT, CB_GETLBTEXTLEN, CB_RESETCONTENT, CB_SETCURSEL, CBS_DROPDOWNLIST,
    ES_AUTOHSCROLL, ES_PASSWORD, GWLP_USERDATA, IDC_ARROW, IDI_APPLICATION, LB_ADDSTRING,
    LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, LBS_NOTIFY, SW_SHOW, WM_APP, WM_CLOSE,
    WM_COMMAND, WM_DESTROY, WM_SETFONT, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_GROUP,
    WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

pub const WM_APP_SETTINGS_SAVED: u32 = WM_APP + 30;
pub const WM_APP_SETTINGS_THEME_PREVIEW: u32 = WM_APP + 31;
pub const WM_APP_SETTINGS_CLOSED: u32 = WM_APP + 32;
const WM_APP_TEST_RESULT: u32 = WM_APP + 35;

const EM_SETPASSWORDCHAR: u32 = 0x00CC;
const BST_CHECKED: usize = 1;
const BST_UNCHECKED: usize = 0;
const LBN_SELCHANGE: u16 = 1;
const BN_CLICKED: u16 = 0;

// Control IDs
const ID_TH_DARK: usize = 101;
const ID_TH_BLACK: usize = 102;
const ID_TH_LIGHT: usize = 103;
const ID_CB_CHK_MODEL: usize = 110;
const ID_CB_CHK_EFFORT: usize = 111;
const ID_BTN_TEST_CHK: usize = 112;
const ID_CB_DEEP_MODEL: usize = 116;
const ID_CB_DEEP_EFFORT: usize = 117;
const ID_BTN_TEST_DEEP: usize = 118;
const ID_CB_POL_MODEL: usize = 113;
const ID_CB_POL_EFFORT: usize = 114;
const ID_BTN_TEST_POL: usize = 115;

const ID_ED_MIN_CHARS: usize = 120;
const ID_ED_PUNCTS: usize = 121;
const ID_ED_EXCL: usize = 122;
const ID_CHK_FOLLOW: usize = 123;
const ID_CHK_AUTO_SENT: usize = 124;
const ID_CHK_AUTO_COMMIT: usize = 125;
const ID_CHK_MOCK: usize = 126;
const ID_RD_CM_CLIP: usize = 127;
const ID_RD_CM_UNI: usize = 128;
const ID_RD_ENT_CHK: usize = 129;
const ID_RD_ENT_COMMIT: usize = 130;

const ID_LB_MODELS: usize = 200;
const ID_BTN_ADD_M: usize = 201;
const ID_BTN_DUP_M: usize = 202;
const ID_BTN_DEL_M: usize = 203;
const ID_PRESET_BASE: usize = 210; // 210..214

const ID_ED_M_NAME: usize = 220;
const ID_ED_M_BASE: usize = 221;
const ID_ED_M_MODEL: usize = 222;
const ID_ED_M_KEY: usize = 223;
const ID_CHK_M_SHOWKEY: usize = 224;
const ID_ED_M_ENV: usize = 225;
const ID_CB_M_EFFORT: usize = 226;
const ID_ED_M_TIMEOUT: usize = 227;
const ID_ED_M_TEMP: usize = 228;
const ID_BTN_TEST_M: usize = 229;
const ID_BTN_APPLY_M: usize = 230;

const ID_LBL_STATUS: usize = 300;
const ID_BTN_OPEN_JSON: usize = 301;
const ID_BTN_CANCEL: usize = 302;
const ID_BTN_SAVE: usize = 303;

pub struct SettingsResultSlot {
    pub saved_cfg: Mutex<Option<Config>>,
    pub preview_theme: Mutex<Option<String>>,
}

impl SettingsResultSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            saved_cfg: Mutex::new(None),
            preview_theme: Mutex::new(None),
        })
    }
}

struct SettingsState {
    hwnd: HWND,
    owner_hwnd: HWND,
    config_path: PathBuf,
    ai_client: AiClient,
    slot: Arc<SettingsResultSlot>,
    cfg: Config,
    models: Vec<ModelProfile>,
    selected_idx: usize,
    id_by_disp: Vec<(String, String)>,
    font_norm: HFONT,
    font_bold: HFONT,
    test_msg: Arc<Mutex<String>>,
    // Control handles
    c_th_dark: HWND,
    c_th_black: HWND,
    c_th_light: HWND,
    c_cb_chk_model: HWND,
    c_cb_chk_effort: HWND,
    c_cb_deep_model: HWND,
    c_cb_deep_effort: HWND,
    c_cb_pol_model: HWND,
    c_cb_pol_effort: HWND,
    c_ed_min_chars: HWND,
    c_ed_puncts: HWND,
    c_ed_excl: HWND,
    c_chk_follow: HWND,
    c_chk_auto_sent: HWND,
    c_chk_auto_commit: HWND,
    c_chk_mock: HWND,
    c_rd_cm_clip: HWND,
    c_rd_cm_uni: HWND,
    c_rd_ent_chk: HWND,
    c_rd_ent_commit: HWND,
    c_lb_models: HWND,
    c_ed_m_name: HWND,
    c_ed_m_base: HWND,
    c_ed_m_model: HWND,
    c_ed_m_key: HWND,
    c_chk_m_showkey: HWND,
    c_ed_m_env: HWND,
    c_cb_m_effort: HWND,
    c_ed_m_timeout: HWND,
    c_ed_m_temp: HWND,
    c_lbl_status: HWND,
}

fn make_font(dpi: u32, pt: f32, bold: bool) -> HFONT {
    let h = -((pt * dpi as f32 / 72.0).round() as i32);
    let face = to_wide("Microsoft YaHei UI");
    unsafe {
        CreateFontW(
            h,
            0,
            0,
            0,
            if bold { FW_BOLD as i32 } else { FW_NORMAL as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_TT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_SWISS) as u32,
            face.as_ptr(),
        )
    }
}

fn get_ctrl_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        from_wide(&buf)
    }
}

fn set_ctrl_text(hwnd: HWND, text: &str) {
    let w = to_wide(text);
    unsafe {
        SetWindowTextW(hwnd, w.as_ptr());
    }
}

fn is_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, 0, 0) as usize == BST_CHECKED }
}

fn set_checked(hwnd: HWND, val: bool) {
    unsafe {
        SendMessageW(
            hwnd,
            BM_SETCHECK,
            if val { BST_CHECKED } else { BST_UNCHECKED },
            0,
        );
    }
}

fn combo_get_text(hwnd: HWND) -> String {
    unsafe {
        let idx = SendMessageW(hwnd, CB_GETCURSEL, 0, 0);
        if idx < 0 {
            return String::new();
        }
        let len = SendMessageW(hwnd, CB_GETLBTEXTLEN, idx as WPARAM, 0);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        SendMessageW(hwnd, CB_GETLBTEXT, idx as WPARAM, buf.as_mut_ptr() as LPARAM);
        from_wide(&buf)
    }
}

fn combo_populate(hwnd: HWND, items: &[String], select_text: &str) {
    unsafe {
        SendMessageW(hwnd, CB_RESETCONTENT, 0, 0);
        let mut sel_idx = 0isize;
        for (i, item) in items.iter().enumerate() {
            let w = to_wide(item);
            SendMessageW(hwnd, CB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            if item == select_text {
                sel_idx = i as isize;
            }
        }
        if !items.is_empty() {
            SendMessageW(hwnd, CB_SETCURSEL, sel_idx as WPARAM, 0);
        }
    }
}

impl SettingsState {
    fn model_display(m: &ModelProfile) -> String {
        let name = if !m.name.trim().is_empty() {
            m.name.trim()
        } else if !m.model.trim().is_empty() {
            m.model.trim()
        } else {
            "未命名"
        };
        let mid = m.model.trim();
        if !mid.is_empty() && mid != name {
            format!("{name} [{mid}]")
        } else {
            name.to_string()
        }
    }

    fn sync_task_model_selections(&mut self) {
        if self.id_by_disp.is_empty() {
            return;
        }
        let chk_disp = combo_get_text(self.c_cb_chk_model);
        if let Some((_, id)) = self.id_by_disp.iter().find(|(d, _)| d == &chk_disp) {
            self.cfg.active_check_model_id = id.clone();
        }
        let deep_disp = combo_get_text(self.c_cb_deep_model);
        if deep_disp == "（跟随润色/查错）" {
            self.cfg.deep_check_model_id.clear();
        } else if let Some((_, id)) = self.id_by_disp.iter().find(|(d, _)| d == &deep_disp) {
            self.cfg.deep_check_model_id = id.clone();
        }
        let pol_disp = combo_get_text(self.c_cb_pol_model);
        if pol_disp == "（跟随自动查错）" {
            self.cfg.active_polish_model_id.clear();
        } else if let Some((_, id)) = self.id_by_disp.iter().find(|(d, _)| d == &pol_disp) {
            self.cfg.active_polish_model_id = id.clone();
        }
    }

    fn refresh_model_lists(&mut self) {
        self.sync_task_model_selections();
        unsafe {
            SendMessageW(self.c_lb_models, LB_RESETCONTENT, 0, 0);
        }
        self.id_by_disp.clear();
        let mut disp_list = Vec::new();
        for m in &self.models {
            let mut d = Self::model_display(m);
            if self.id_by_disp.iter().any(|(dd, _)| dd == &d) {
                d = format!("{d} ({})", m.id);
            }
            let w = to_wide(&d);
            unsafe {
                SendMessageW(self.c_lb_models, LB_ADDSTRING, 0, w.as_ptr() as LPARAM);
            }
            self.id_by_disp.push((d.clone(), m.id.clone()));
            disp_list.push(d);
        }

        let chk_disp = self
            .id_by_disp
            .iter()
            .find(|(_, id)| id == &self.cfg.active_check_model_id)
            .map(|(d, _)| d.clone())
            .unwrap_or_else(|| disp_list.first().cloned().unwrap_or_default());
        combo_populate(self.c_cb_chk_model, &disp_list, &chk_disp);

        let mut deep_list = vec!["（跟随润色/查错）".to_string()];
        deep_list.extend(disp_list.iter().cloned());
        let deep_disp = if self.cfg.deep_check_model_id.is_empty() {
            "（跟随润色/查错）".to_string()
        } else {
            self.id_by_disp
                .iter()
                .find(|(_, id)| id == &self.cfg.deep_check_model_id)
                .map(|(d, _)| d.clone())
                .unwrap_or_else(|| "（跟随润色/查错）".to_string())
        };
        combo_populate(self.c_cb_deep_model, &deep_list, &deep_disp);

        let mut pol_list = vec!["（跟随自动查错）".to_string()];
        pol_list.extend(disp_list.iter().cloned());
        let pol_disp = if self.cfg.active_polish_model_id.is_empty() {
            "（跟随自动查错）".to_string()
        } else {
            self.id_by_disp
                .iter()
                .find(|(_, id)| id == &self.cfg.active_polish_model_id)
                .map(|(d, _)| d.clone())
                .unwrap_or_else(|| "（跟随自动查错）".to_string())
        };
        combo_populate(self.c_cb_pol_model, &pol_list, &pol_disp);

        if !self.models.is_empty() {
            self.selected_idx = self.selected_idx.min(self.models.len() - 1);
            unsafe {
                SendMessageW(self.c_lb_models, LB_SETCURSEL, self.selected_idx, 0);
            }
        }
    }

    fn load_model_to_editor(&self, idx: usize) {
        let Some(m) = self.models.get(idx) else {
            return;
        };
        set_ctrl_text(self.c_ed_m_name, &m.name);
        set_ctrl_text(self.c_ed_m_base, &m.api_base);
        set_ctrl_text(self.c_ed_m_model, &m.model);
        set_ctrl_text(self.c_ed_m_key, &m.api_key);
        set_ctrl_text(self.c_ed_m_env, &m.api_key_env);
        set_ctrl_text(self.c_ed_m_timeout, &format!("{}", m.timeout_sec));
        set_ctrl_text(self.c_ed_m_temp, &format!("{}", m.temperature));
        let ef_items: Vec<String> = REASONING_OPTIONS.iter().map(|(_, v)| (*v).to_string()).collect();
        combo_populate(self.c_cb_m_effort, &ef_items, reasoning_label(&m.default_reasoning));
    }

    fn read_editor_profile(&self, base_id: &str) -> ModelProfile {
        let timeout_sec = get_ctrl_text(self.c_ed_m_timeout)
            .trim()
            .parse::<f64>()
            .unwrap_or(15.0)
            .max(2.0);
        let temperature = get_ctrl_text(self.c_ed_m_temp)
            .trim()
            .parse::<f64>()
            .unwrap_or(0.1)
            .clamp(0.0, 2.0);
        let model = get_ctrl_text(self.c_ed_m_model).trim().to_string();
        let raw_name = get_ctrl_text(self.c_ed_m_name).trim().to_string();
        let name = if raw_name.is_empty() {
            if model.is_empty() {
                "未命名模型".to_string()
            } else {
                model.clone()
            }
        } else {
            raw_name
        };
        ModelProfile {
            id: base_id.to_string(),
            name,
            api_base: get_ctrl_text(self.c_ed_m_base).trim().to_string(),
            api_key: get_ctrl_text(self.c_ed_m_key).trim().to_string(),
            api_key_env: get_ctrl_text(self.c_ed_m_env).trim().to_string(),
            model,
            timeout_sec,
            temperature,
            default_reasoning: reasoning_code_from_label(&combo_get_text(self.c_cb_m_effort)),
        }
    }

    fn save_current_editor_silent(&mut self) {
        if let Some(cur) = self.models.get(self.selected_idx) {
            let id = cur.id.clone();
            let updated = self.read_editor_profile(&id);
            self.models[self.selected_idx] = updated;
        }
    }

    fn build_cfg(&mut self) -> Config {
        self.save_current_editor_silent();
        let mut c = self.cfg.clone();
        c.theme = if is_checked(self.c_th_black) {
            "black".to_string()
        } else if is_checked(self.c_th_light) {
            "light".to_string()
        } else {
            "dark".to_string()
        };
        c.models = self.models.clone();

        let chk_disp = combo_get_text(self.c_cb_chk_model);
        c.active_check_model_id = self
            .id_by_disp
            .iter()
            .find(|(d, _)| d == &chk_disp)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| c.models.first().map(|m| m.id.clone()).unwrap_or_default());

        let deep_disp = combo_get_text(self.c_cb_deep_model);
        c.deep_check_model_id = if deep_disp == "（跟随润色/查错）" || deep_disp.is_empty() {
            String::new()
        } else {
            self.id_by_disp
                .iter()
                .find(|(d, _)| d == &deep_disp)
                .map(|(_, id)| id.clone())
                .unwrap_or_default()
        };

        let pol_disp = combo_get_text(self.c_cb_pol_model);
        c.active_polish_model_id = if pol_disp == "（跟随自动查错）" || pol_disp.is_empty() {
            String::new()
        } else {
            self.id_by_disp
                .iter()
                .find(|(d, _)| d == &pol_disp)
                .map(|(_, id)| id.clone())
                .unwrap_or_default()
        };

        c.check_reasoning_effort = reasoning_code_from_label(&combo_get_text(self.c_cb_chk_effort));
        c.deep_check_reasoning_effort = reasoning_code_from_label(&combo_get_text(self.c_cb_deep_effort));
        c.polish_reasoning_effort = reasoning_code_from_label(&combo_get_text(self.c_cb_pol_effort));
        c.min_chars_for_ai = get_ctrl_text(self.c_ed_min_chars)
            .trim()
            .parse::<usize>()
            .unwrap_or(3)
            .max(1);
        let puncts = get_ctrl_text(self.c_ed_puncts).trim().to_string();
        c.sentence_end_chars = if puncts.is_empty() {
            "。！？，；!?,;".to_string()
        } else {
            puncts
        };
        c.excluded_processes = get_ctrl_text(self.c_ed_excl)
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        c.follow_caret = is_checked(self.c_chk_follow);
        c.auto_check_on_sentence_end = is_checked(self.c_chk_auto_sent);
        c.auto_commit_when_no_issues = is_checked(self.c_chk_auto_commit);
        c.mock_mode_when_no_key = is_checked(self.c_chk_mock);
        c.commit_method = if is_checked(self.c_rd_cm_uni) {
            "unicode".to_string()
        } else {
            "clipboard".to_string()
        };
        c.buffered_enter_action = if is_checked(self.c_rd_ent_chk) {
            "check".to_string()
        } else {
            "commit".to_string()
        };
        c
    }

    fn run_test(
        &mut self,
        task: &'static str,
        profile_override: Option<ModelProfile>,
        effort_override: Option<String>,
    ) {
        let cfg = self.build_cfg();
        set_ctrl_text(self.c_lbl_status, "正在测试模型连接与响应…");
        let client = self.ai_client.clone();
        let hwnd = self.hwnd as usize;
        let msg_slot = self.test_msg.clone();
        thread::spawn(move || {
            let res = client.call_ai(
                "我明天在次去公司提交做业。",
                &cfg,
                task,
                profile_override.as_ref(),
                effort_override.as_deref(),
            );
            let txt = match res {
                Ok(r) => format!("成功：{}，检出 {} 条建议", r.model_label, r.issues.len()),
                Err(e) => {
                    let short: String = e.chars().take(100).collect();
                    format!("失败：{short}")
                }
            };
            if let Ok(mut g) = msg_slot.lock() {
                *g = txt;
            }
            unsafe {
                PostMessageW(hwnd as HWND, WM_APP_TEST_RESULT, 0, 0);
            }
        });
    }
}

pub fn open_settings_window(
    existing_hwnd: HWND,
    owner_hwnd: HWND,
    config_path: PathBuf,
    ai_client: AiClient,
    cfg: &Config,
    slot: Arc<SettingsResultSlot>,
) -> HWND {
    unsafe {
        if !existing_hwnd.is_null() && IsWindow(existing_hwnd) != 0 {
            ShowWindow(existing_hwnd, SW_SHOW);
            SetForegroundWindow(existing_hwnd);
            return existing_hwnd;
        }
    }

    let hinst = unsafe { GetModuleHandleW(null()) };
    let cls = to_wide("RimeAIBufferSettingsWnd");
    unsafe {
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadIconW(null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (windows_sys::Win32::Graphics::Gdi::COLOR_BTNFACE + 1) as _,
            lpszMenuName: null(),
            lpszClassName: cls.as_ptr(),
        };
        RegisterClassW(&wc);
    }

    let dpi = get_window_dpi(owner_hwnd);
    let sc = |v: i32| -> i32 { (v as f32 * dpi as f32 / 96.0).round() as i32 };
    let win_w = sc(780);
    let win_h = sc(696);
    let (ml, mt, mr, mb) = get_monitor_work_area(0, 0);
    let wx = ml + ((mr - ml) - win_w) / 2;
    let wy = mt + ((mb - mt) - win_h) / 2;

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            cls.as_ptr(),
            to_wide("AI 缓存校对 · 独立设置 (Rust 原生版)").as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            wx,
            wy,
            win_w,
            win_h,
            null_mut(),
            null_mut(),
            hinst,
            null(),
        )
    };

    let font_norm = make_font(dpi, 9.0, false);
    let font_bold = make_font(dpi, 9.0, true);

    let mk = |class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, id: usize, bold: bool| -> HWND {
        unsafe {
            let c = CreateWindowExW(
                ex,
                to_wide(class).as_ptr(),
                to_wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                sc(x),
                sc(y),
                sc(w),
                sc(h),
                hwnd,
                id as _,
                hinst,
                null(),
            );
            SendMessageW(
                c,
                WM_SETFONT,
                if bold { font_bold } else { font_norm } as WPARAM,
                1,
            );
            c
        }
    };

    // --- Section 1: Theme + Task Model Selection ---
    mk("BUTTON", "外观主题与任务模型选择", BS_GROUPBOX as u32, 0, 12, 8, 740, 170, 0, true);
    mk("STATIC", "外观主题：", 0, 0, 26, 32, 86, 20, 0, false);
    let c_th_dark = mk("BUTTON", "深色模式", (BS_AUTORADIOBUTTON as u32) | WS_GROUP | WS_TABSTOP, 0, 114, 30, 96, 22, ID_TH_DARK, false);
    let c_th_black = mk("BUTTON", "纯黑模式 (OLED)", BS_AUTORADIOBUTTON as u32, 0, 216, 30, 135, 22, ID_TH_BLACK, false);
    let c_th_light = mk("BUTTON", "浅色模式", BS_AUTORADIOBUTTON as u32, 0, 358, 30, 96, 22, ID_TH_LIGHT, false);

    mk("STATIC", "自动查错：", 0, 0, 26, 66, 86, 20, 0, false);
    let c_cb_chk_model = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 114, 62, 254, 220, ID_CB_CHK_MODEL, false);
    mk("STATIC", "思考深度：", 0, 0, 378, 66, 72, 20, 0, false);
    let c_cb_chk_effort = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 452, 62, 210, 220, ID_CB_CHK_EFFORT, false);
    mk("BUTTON", "测试", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 672, 61, 66, 25, ID_BTN_TEST_CHK, false);

    mk("STATIC", "精校(Alt+G)：", 0, 0, 26, 102, 86, 20, 0, false);
    let c_cb_deep_model = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 114, 98, 254, 220, ID_CB_DEEP_MODEL, false);
    mk("STATIC", "思考深度：", 0, 0, 378, 102, 72, 20, 0, false);
    let c_cb_deep_effort = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 452, 98, 210, 220, ID_CB_DEEP_EFFORT, false);
    mk("BUTTON", "测试", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 672, 97, 66, 25, ID_BTN_TEST_DEEP, false);

    mk("STATIC", "润色(Alt+R)：", 0, 0, 26, 138, 86, 20, 0, false);
    let c_cb_pol_model = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 114, 134, 254, 220, ID_CB_POL_MODEL, false);
    mk("STATIC", "思考深度：", 0, 0, 378, 138, 72, 20, 0, false);
    let c_cb_pol_effort = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 452, 134, 210, 220, ID_CB_POL_EFFORT, false);
    mk("BUTTON", "测试", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 672, 133, 66, 25, ID_BTN_TEST_POL, false);

    // --- Section 2: Model Library Manager ---
    mk("BUTTON", "模型库管理（单独配置模型参数）", BS_GROUPBOX as u32, 0, 12, 186, 740, 252, 0, true);
    let c_lb_models = mk("LISTBOX", "", (LBS_NOTIFY as u32) | WS_BORDER | WS_VSCROLL | WS_TABSTOP, 0, 24, 210, 195, 184, ID_LB_MODELS, false);
    mk("BUTTON", "+ 新增", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 24, 400, 62, 26, ID_BTN_ADD_M, true);
    mk("BUTTON", "复制", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 90, 400, 62, 26, ID_BTN_DUP_M, false);
    mk("BUTTON", "删除", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 156, 400, 62, 26, ID_BTN_DEL_M, false);

    // Presets row
    mk("STATIC", "预设：", 0, 0, 232, 212, 42, 20, 0, false);
    let preset_w = [76, 124, 66, 102, 82];
    let mut px = 276;
    for (i, &(label, _, _)) in PRESETS.iter().enumerate() {
        let pw = preset_w[i];
        mk("BUTTON", label, (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, px, 208, pw, 23, ID_PRESET_BASE + i, false);
        px += pw + 4;
    }

    mk("STATIC", "显示名称：", 0, 0, 232, 242, 78, 20, 0, false);
    let c_ed_m_name = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 314, 239, 424, 22, ID_ED_M_NAME, false);

    mk("STATIC", "Base URL：", 0, 0, 232, 270, 78, 20, 0, false);
    let c_ed_m_base = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 314, 267, 424, 22, ID_ED_M_BASE, false);

    mk("STATIC", "Model 名称：", 0, 0, 232, 298, 78, 20, 0, false);
    let c_ed_m_model = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 314, 295, 424, 22, ID_ED_M_MODEL, false);

    mk("STATIC", "API Key：", 0, 0, 232, 326, 78, 20, 0, false);
    let c_ed_m_key = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | (ES_PASSWORD as u32) | WS_TABSTOP, 0, 314, 323, 362, 22, ID_ED_M_KEY, false);
    let c_chk_m_showkey = mk("BUTTON", "显示", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP, 0, 682, 323, 56, 22, ID_CHK_M_SHOWKEY, false);

    mk("STATIC", "环境变量：", 0, 0, 232, 354, 78, 20, 0, false);
    let c_ed_m_env = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 314, 351, 190, 22, ID_ED_M_ENV, false);
    mk("STATIC", "默认思考：", 0, 0, 514, 354, 66, 20, 0, false);
    let c_cb_m_effort = mk("COMBOBOX", "", (CBS_DROPDOWNLIST as u32) | WS_VSCROLL | WS_TABSTOP, 0, 582, 350, 156, 200, ID_CB_M_EFFORT, false);

    mk("STATIC", "超时(秒)：", 0, 0, 232, 382, 78, 20, 0, false);
    let c_ed_m_timeout = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 314, 379, 72, 22, ID_ED_M_TIMEOUT, false);
    mk("STATIC", "温度(0~1)：", 0, 0, 400, 382, 76, 20, 0, false);
    let c_ed_m_temp = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 478, 379, 72, 22, ID_ED_M_TEMP, false);

    mk("BUTTON", "测试此模型", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 524, 404, 96, 26, ID_BTN_TEST_M, false);
    mk("BUTTON", "应用到当前模型", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 626, 404, 112, 26, ID_BTN_APPLY_M, true);

    // --- Section 3: Behavior & Commit ---
    mk("BUTTON", "行为与提交设置", BS_GROUPBOX as u32, 0, 12, 446, 740, 152, 0, true);
    mk("STATIC", "最小字数：", 0, 0, 26, 470, 72, 20, 0, false);
    let c_ed_min_chars = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 100, 467, 56, 22, ID_ED_MIN_CHARS, false);
    mk("STATIC", "触发查错标点：", 0, 0, 174, 470, 96, 20, 0, false);
    let c_ed_puncts = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 272, 467, 160, 22, ID_ED_PUNCTS, false);
    mk("STATIC", "排除进程：", 0, 0, 446, 470, 68, 20, 0, false);
    let c_ed_excl = mk("EDIT", "", WS_BORDER | (ES_AUTOHSCROLL as u32) | WS_TABSTOP, 0, 516, 467, 222, 22, ID_ED_EXCL, false);

    let c_chk_follow = mk("BUTTON", "跟随输入光标", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP, 0, 26, 502, 130, 22, ID_CHK_FOLLOW, false);
    let c_chk_auto_sent = mk("BUTTON", "句末标点自动查错", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP, 0, 168, 502, 150, 22, ID_CHK_AUTO_SENT, false);
    let c_chk_auto_commit = mk("BUTTON", "无错误时自动提交", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP, 0, 330, 502, 150, 22, ID_CHK_AUTO_COMMIT, false);
    let c_chk_mock = mk("BUTTON", "无 Key 启用演示 Mock", (BS_AUTOCHECKBOX as u32) | WS_TABSTOP, 0, 492, 502, 180, 22, ID_CHK_MOCK, false);

    mk("STATIC", "提交方式：", 0, 0, 26, 534, 72, 20, 0, false);
    let c_rd_cm_clip = mk("BUTTON", "剪贴板粘贴（推荐，自动还原）", (BS_AUTORADIOBUTTON as u32) | WS_GROUP | WS_TABSTOP, 0, 102, 532, 230, 22, ID_RD_CM_CLIP, false);
    let c_rd_cm_uni = mk("BUTTON", "Unicode 逐字输入（不碰剪贴板）", BS_AUTORADIOBUTTON as u32, 0, 344, 532, 240, 22, ID_RD_CM_UNI, false);

    mk("STATIC", "非输入态回车：", 0, 0, 26, 564, 96, 20, 0, false);
    let c_rd_ent_chk = mk("BUTTON", "先 AI 查错，无误后上屏", (BS_AUTORADIOBUTTON as u32) | WS_GROUP | WS_TABSTOP, 0, 126, 562, 200, 22, ID_RD_ENT_CHK, false);
    let c_rd_ent_commit = mk("BUTTON", "直接将缓冲内容上屏", BS_AUTORADIOBUTTON as u32, 0, 344, 562, 190, 22, ID_RD_ENT_COMMIT, false);

    // --- Footer ---
    let c_lbl_status = mk("STATIC", "就绪（自动查错：句末/空格；深度精校：Alt+G；润色：Alt+R）", 0, 0, 14, 606, 738, 20, ID_LBL_STATUS, false);
    mk("BUTTON", "打开 JSON", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 14, 630, 96, 28, ID_BTN_OPEN_JSON, false);
    mk("BUTTON", "取消", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 546, 630, 88, 28, ID_BTN_CANCEL, false);
    mk("BUTTON", "保存生效", (BS_PUSHBUTTON as u32) | WS_TABSTOP, 0, 642, 630, 110, 28, ID_BTN_SAVE, true);

    let mut st = Box::new(SettingsState {
        hwnd,
        owner_hwnd,
        config_path,
        ai_client,
        slot,
        cfg: cfg.clone(),
        models: cfg.models.clone(),
        selected_idx: 0,
        id_by_disp: Vec::new(),
        font_norm,
        font_bold,
        test_msg: Arc::new(Mutex::new(String::new())),
        c_th_dark,
        c_th_black,
        c_th_light,
        c_cb_chk_model,
        c_cb_chk_effort,
        c_cb_deep_model,
        c_cb_deep_effort,
        c_cb_pol_model,
        c_cb_pol_effort,
        c_ed_min_chars,
        c_ed_puncts,
        c_ed_excl,
        c_chk_follow,
        c_chk_auto_sent,
        c_chk_auto_commit,
        c_chk_mock,
        c_rd_cm_clip,
        c_rd_cm_uni,
        c_rd_ent_chk,
        c_rd_ent_commit,
        c_lb_models,
        c_ed_m_name,
        c_ed_m_base,
        c_ed_m_model,
        c_ed_m_key,
        c_chk_m_showkey,
        c_ed_m_env,
        c_cb_m_effort,
        c_ed_m_timeout,
        c_ed_m_temp,
        c_lbl_status,
    });

    // Populate initial values
    set_checked(st.c_th_dark, st.cfg.theme == "dark");
    set_checked(st.c_th_black, st.cfg.theme == "black");
    set_checked(st.c_th_light, st.cfg.theme == "light");

    let ef_items: Vec<String> = REASONING_OPTIONS.iter().map(|(_, v)| (*v).to_string()).collect();
    combo_populate(st.c_cb_chk_effort, &ef_items, reasoning_label(&st.cfg.check_reasoning_effort));
    combo_populate(st.c_cb_deep_effort, &ef_items, reasoning_label(&st.cfg.deep_check_reasoning_effort));
    combo_populate(st.c_cb_pol_effort, &ef_items, reasoning_label(&st.cfg.polish_reasoning_effort));

    set_ctrl_text(st.c_ed_min_chars, &st.cfg.min_chars_for_ai.to_string());
    set_ctrl_text(st.c_ed_puncts, &st.cfg.sentence_end_chars);
    set_ctrl_text(st.c_ed_excl, &st.cfg.excluded_processes.join(", "));
    set_checked(st.c_chk_follow, st.cfg.follow_caret);
    set_checked(st.c_chk_auto_sent, st.cfg.auto_check_on_sentence_end);
    set_checked(st.c_chk_auto_commit, st.cfg.auto_commit_when_no_issues);
    set_checked(st.c_chk_mock, st.cfg.mock_mode_when_no_key);
    set_checked(st.c_rd_cm_clip, st.cfg.commit_method != "unicode");
    set_checked(st.c_rd_cm_uni, st.cfg.commit_method == "unicode");
    set_checked(st.c_rd_ent_chk, st.cfg.buffered_enter_action == "check");
    set_checked(st.c_rd_ent_commit, st.cfg.buffered_enter_action != "check");

    st.refresh_model_lists();
    st.load_model_to_editor(0);

    let ptr = Box::into_raw(st);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }
    hwnd
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let st = &mut *ptr;

    match msg {
        WM_APP_TEST_RESULT => {
            if let Ok(g) = st.test_msg.lock() {
                set_ctrl_text(st.c_lbl_status, &g);
            }
            return 0;
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = ((wparam >> 16) & 0xFFFF) as u16;
            match id {
                ID_TH_DARK | ID_TH_BLACK | ID_TH_LIGHT if code == BN_CLICKED => {
                    let tk = match id {
                        ID_TH_BLACK => "black",
                        ID_TH_LIGHT => "light",
                        _ => "dark",
                    };
                    if let Ok(mut g) = st.slot.preview_theme.lock() {
                        *g = Some(tk.to_string());
                    }
                    PostMessageW(st.owner_hwnd, WM_APP_SETTINGS_THEME_PREVIEW, 0, 0);
                }
                ID_LB_MODELS if code == LBN_SELCHANGE => {
                    let sel = SendMessageW(st.c_lb_models, LB_GETCURSEL, 0, 0);
                    if sel >= 0 && (sel as usize) < st.models.len() {
                        st.save_current_editor_silent();
                        st.selected_idx = sel as usize;
                        st.load_model_to_editor(st.selected_idx);
                    }
                }
                ID_BTN_ADD_M if code == BN_CLICKED => {
                    st.save_current_editor_silent();
                    let nid = make_profile_id(&st.models);
                    st.models.push(ModelProfile {
                        id: nid,
                        name: "新模型".to_string(),
                        api_base: "https://api.deepseek.com/v1".to_string(),
                        api_key: String::new(),
                        api_key_env: "AI_BUFFER_API_KEY".to_string(),
                        model: "deepseek-chat".to_string(),
                        timeout_sec: 15.0,
                        temperature: 0.1,
                        default_reasoning: "default".to_string(),
                    });
                    st.selected_idx = st.models.len() - 1;
                    st.refresh_model_lists();
                    st.load_model_to_editor(st.selected_idx);
                    set_ctrl_text(st.c_lbl_status, "已新增模型，请填写参数后点击「应用到当前模型」或「保存生效」。");
                }
                ID_BTN_DUP_M if code == BN_CLICKED => {
                    st.save_current_editor_silent();
                    if let Some(cur) = st.models.get(st.selected_idx).cloned() {
                        let mut cp = cur;
                        cp.id = make_profile_id(&st.models);
                        cp.name = format!("{} (副本)", cp.name);
                        st.models.push(cp);
                        st.selected_idx = st.models.len() - 1;
                        st.refresh_model_lists();
                        st.load_model_to_editor(st.selected_idx);
                    }
                }
                ID_BTN_DEL_M if code == BN_CLICKED => {
                    if st.models.len() <= 1 {
                        set_ctrl_text(st.c_lbl_status, "至少需保留 1 个模型配置。");
                    } else if st.selected_idx < st.models.len() {
                        st.models.remove(st.selected_idx);
                        if st.selected_idx >= st.models.len() {
                            st.selected_idx = st.models.len() - 1;
                        }
                        st.refresh_model_lists();
                        st.load_model_to_editor(st.selected_idx);
                    }
                }
                x if (ID_PRESET_BASE..ID_PRESET_BASE + PRESETS.len()).contains(&x) && code == BN_CLICKED => {
                    let (label, base, model) = PRESETS[x - ID_PRESET_BASE];
                    set_ctrl_text(st.c_ed_m_name, label);
                    set_ctrl_text(st.c_ed_m_base, base);
                    set_ctrl_text(st.c_ed_m_model, model);
                }
                ID_CHK_M_SHOWKEY if code == BN_CLICKED => {
                    let show = is_checked(st.c_chk_m_showkey);
                    SendMessageW(
                        st.c_ed_m_key,
                        EM_SETPASSWORDCHAR,
                        if show { 0 } else { '*' as usize },
                        0,
                    );
                    windows_sys::Win32::Graphics::Gdi::InvalidateRect(st.c_ed_m_key, null(), 1);
                }
                ID_BTN_APPLY_M if code == BN_CLICKED => {
                    st.save_current_editor_silent();
                    st.refresh_model_lists();
                    set_ctrl_text(st.c_lbl_status, "已更新当前模型参数（点击「保存生效」写入配置）。");
                }
                ID_BTN_TEST_M if code == BN_CLICKED => {
                    let prof = st.read_editor_profile("test");
                    let ef = prof.default_reasoning.clone();
                    st.run_test("check", Some(prof), Some(ef));
                }
                ID_BTN_TEST_CHK if code == BN_CLICKED => {
                    st.run_test("check", None, None);
                }
                ID_BTN_TEST_DEEP if code == BN_CLICKED => {
                    st.run_test("deep_check", None, None);
                }
                ID_BTN_TEST_POL if code == BN_CLICKED => {
                    st.run_test("polish", None, None);
                }
                ID_BTN_OPEN_JSON if code == BN_CLICKED => {
                    open_file_in_shell(&st.config_path);
                }
                ID_BTN_CANCEL if code == BN_CLICKED => {
                    if let Ok(mut g) = st.slot.preview_theme.lock() {
                        *g = None;
                    }
                    PostMessageW(st.owner_hwnd, WM_APP_SETTINGS_THEME_PREVIEW, 0, 0);
                    DestroyWindow(hwnd);
                }
                ID_BTN_SAVE if code == BN_CLICKED => {
                    let new_cfg = st.build_cfg();
                    if let Err(e) = save_config(&st.config_path, &new_cfg) {
                        set_ctrl_text(st.c_lbl_status, &format!("保存失败：{e}"));
                    } else {
                        if let Ok(mut g) = st.slot.saved_cfg.lock() {
                            *g = Some(new_cfg);
                        }
                        PostMessageW(st.owner_hwnd, WM_APP_SETTINGS_SAVED, 0, 0);
                        DestroyWindow(hwnd);
                    }
                }
                _ => {}
            }
            return 0;
        }
        WM_CLOSE => {
            if let Ok(mut g) = st.slot.preview_theme.lock() {
                *g = None;
            }
            PostMessageW(st.owner_hwnd, WM_APP_SETTINGS_THEME_PREVIEW, 0, 0);
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            let owner = st.owner_hwnd;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let boxed = Box::from_raw(ptr);
            if !boxed.font_norm.is_null() {
                DeleteObject(boxed.font_norm as _);
            }
            if !boxed.font_bold.is_null() {
                DeleteObject(boxed.font_bold as _);
            }
            if owner.is_null() {
                PostQuitMessage(0);
            } else {
                PostMessageW(owner, WM_APP_SETTINGS_CLOSED, 0, 0);
            }
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
