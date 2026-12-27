use crate::ai::{build_diff_issues, char_len, char_slice, char_to_byte_idx, AiResult, Decision, Issue};
use crate::config::Config;
use crate::ipc::{CandidateItem, IpcEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanStyle {
    Normal,
    CurArrow,
    DelCur,
    AddCur,
    DelPend,
    AddPend,
    Accepted,
    Preedit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledSpan {
    pub text: String,
    pub style: SpanStyle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Muted,
    Accent,
    Green,
    Yellow,
    Red,
}

#[derive(Debug, Clone)]
pub struct RenderSnapshot {
    pub visible: bool,
    pub editing: bool,
    pub badge_text: String,
    pub badge_tone: StatusTone,
    pub count_text: String,
    pub ai_status_text: String,
    pub ai_status_tone: StatusTone,
    pub model_label: String,
    pub spans: Vec<StyledSpan>,
    pub cands: Vec<CandidateItem>,
    pub sel: usize,
    pub page: usize,
    pub has_next: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufferAction {
    Prewarm,
    ScheduleAutoCheck,
    TriggerAi {
        gen: u64,
        snapshot: String,
        pinyin: String,
        task: String,
        is_auto: bool,
    },
    CommitText(String),
    EnterEdit,
    OpenSettings,
    Hide,
}

#[derive(Debug, Clone)]
pub struct BufferState {
    pub buffer_text: String,
    pub live_preedit: String,
    pub live_cands: Vec<CandidateItem>,
    pub live_sel: usize,
    pub live_page: usize,
    pub live_has_next: bool,
    pub draft_editing: bool,

    pub ai_busy: bool,
    pub ai_gen: u64,
    pub ai_error: String,
    pub ai_has_result: bool,
    pub checked_prefix_len: usize,
    pub last_checked_text: String,
    pub in_flight_text: String,
    pub in_flight_task: String,
    pub recheck_pending: bool,
    pub auto_commit_on_clean: bool,
    pinyin_segments: Vec<(usize, String)>,
    pinyin_aligned: bool,

    pub issues: Vec<Issue>,
    pub issue_idx: usize,
    pub issue_nav_active: bool,
    pub polished_text: String,
    pub show_polish: bool,
    pub model_label: String,
    pub toast_msg: Option<String>,
}

impl Default for BufferState {
    fn default() -> Self {
        Self {
            buffer_text: String::new(),
            live_preedit: String::new(),
            live_cands: Vec::new(),
            live_sel: 0,
            live_page: 0,
            live_has_next: false,
            draft_editing: false,
            ai_busy: false,
            ai_gen: 0,
            ai_error: String::new(),
            ai_has_result: false,
            checked_prefix_len: 0,
            last_checked_text: String::new(),
            in_flight_text: String::new(),
            in_flight_task: String::new(),
            recheck_pending: false,
            auto_commit_on_clean: false,
            pinyin_segments: Vec::new(),
            pinyin_aligned: true,
            issues: Vec::new(),
            issue_idx: 0,
            issue_nav_active: false,
            polished_text: String::new(),
            show_polish: false,
            model_label: String::new(),
            toast_msg: None,
        }
    }
}

impl BufferState {
    pub fn pending_indices(&self) -> Vec<usize> {
        self.issues
            .iter()
            .enumerate()
            .filter_map(|(i, x)| (x.decision == Decision::Pending).then_some(i))
            .collect()
    }

    pub fn has_buf(&self) -> bool {
        !self.buffer_text.is_empty()
    }

    pub fn has_pend(&self) -> bool {
        self.issues.iter().any(|x| x.decision == Decision::Pending)
    }

    pub fn has_enough_chars(cfg: &Config, text: &str) -> bool {
        let count = text
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count();
        count >= cfg.min_chars_for_ai
    }

    pub fn handle_event(&mut self, cfg: &Config, ev: IpcEvent) -> Vec<BufferAction> {
        let mut actions = Vec::new();
        self.toast_msg = None;

        match ev {
            IpcEvent::Preedit {
                text,
                cands,
                sel,
                page,
                has_next,
            } => {
                if self.draft_editing {
                    return actions;
                }
                // librime appends U+2038 (‸) as a preedit caret marker, which lacks a glyph in
                // Microsoft YaHei under GDI and renders as a tofu box (□).
                let clean_preedit = text.trim_end_matches('\u{2038}').replace('\u{2038}', "|");
                self.live_preedit = clean_preedit;
                self.live_cands = cands;
                self.live_sel = sel;
                self.live_page = page;
                self.live_has_next = has_next;
                if !self.live_preedit.is_empty() || !self.live_cands.is_empty() {
                    actions.push(BufferAction::Prewarm);
                } else if self.buffer_text.is_empty() && !self.ai_busy {
                    actions.push(BufferAction::Hide);
                }
            }
            IpcEvent::Append { text, auto_check } => {
                if text.is_empty() {
                    return actions;
                }
                let seg_chars = char_len(&text);
                let prev_preedit = self.live_preedit.trim().to_string();
                self.live_preedit.clear();
                self.live_cands.clear();
                self.buffer_text.push_str(&text);
                if self.pinyin_aligned {
                    let has_latin = prev_preedit.chars().any(|c| c.is_ascii_alphabetic());
                    if has_latin {
                        let norm_py: String = prev_preedit
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ");
                        self.pinyin_segments.push((seg_chars, norm_py));
                    } else if text.chars().all(|c| !('\u{4e00}'..='\u{9fff}').contains(&c)) {
                        // Punctuation / digits / ASCII appended directly
                        self.pinyin_segments.push((seg_chars, text.clone()));
                    } else {
                        self.pinyin_aligned = false;
                        self.pinyin_segments.clear();
                    }
                }
                let puncts = if cfg.sentence_end_chars.is_empty() {
                    "。！？，；!?,;"
                } else {
                    cfg.sentence_end_chars.as_str()
                };
                let should_auto =
                    auto_check || text.chars().any(|ch| puncts.contains(ch));
                actions.push(BufferAction::Prewarm);
                if should_auto
                    && cfg.auto_check_on_sentence_end
                    && Self::has_enough_chars(cfg, &self.buffer_text)
                {
                    actions.push(BufferAction::ScheduleAutoCheck);
                }
            }
            IpcEvent::Backspace => {
                if !self.buffer_text.is_empty() {
                    self.buffer_text.pop();
                    self.sync_pinyin_after_trim();
                    self.prune_issues_after_trim();
                    if self.buffer_text.is_empty() && self.live_preedit.is_empty() {
                        actions.push(BufferAction::Hide);
                    }
                }
            }
            IpcEvent::BackspaceWord => {
                if !self.buffer_text.is_empty() {
                    self.trim_trailing_word();
                    self.sync_pinyin_after_trim();
                    self.prune_issues_after_trim();
                    if self.buffer_text.is_empty() && self.live_preedit.is_empty() {
                        actions.push(BufferAction::Hide);
                    }
                }
            }
            IpcEvent::BufSpace => {
                actions.extend(self.handle_buffer_space(cfg));
            }
            IpcEvent::BufEnter | IpcEvent::Enter => {
                actions.extend(self.handle_buffer_enter());
            }
            IpcEvent::BufTab | IpcEvent::AiNext => {
                self.inline_next_issue();
            }
            IpcEvent::BufShiftTab | IpcEvent::AiPrev => {
                self.inline_prev_issue();
            }
            IpcEvent::Edit => {
                if !self.buffer_text.is_empty() {
                    actions.push(BufferAction::EnterEdit);
                }
            }
            IpcEvent::Check => {
                if !self.buffer_text.is_empty() && !self.ai_busy {
                    if let Some(a) = self.start_ai(cfg, "check", false, false) {
                        actions.push(a);
                    }
                }
            }
            IpcEvent::DeepCheck => {
                if !self.buffer_text.is_empty() {
                    if let Some(a) = self.start_ai(cfg, "deep_check", false, false) {
                        actions.push(a);
                    }
                }
            }
            IpcEvent::Polish => {
                if !self.buffer_text.is_empty() && !self.ai_busy {
                    if let Some(a) = self.start_ai(cfg, "polish", false, false) {
                        actions.push(a);
                    }
                }
            }
            IpcEvent::AiAccept => {
                self.inline_accept_current();
            }
            IpcEvent::AiSkip => {
                self.inline_skip_current();
            }
            IpcEvent::AiAcceptAll => {
                self.inline_accept_all();
            }
            IpcEvent::AiTogglePolish => {
                if let Some(a) = self.inline_toggle_polish(cfg) {
                    actions.push(a);
                }
            }
            IpcEvent::CommitRaw => {
                if let Some(a) = self.commit_raw_now() {
                    actions.push(a);
                }
            }
            IpcEvent::Clear => {
                self.clear_buffer();
                actions.push(BufferAction::Hide);
            }
            IpcEvent::Toggle { enabled } => {
                if !enabled {
                    self.live_preedit.clear();
                    self.live_cands.clear();
                    self.draft_editing = false;
                    actions.push(BufferAction::Hide);
                }
            }
            IpcEvent::Settings => {
                actions.push(BufferAction::OpenSettings);
            }
        }
        actions
    }

    pub fn fire_auto_check(&mut self, cfg: &Config) -> Option<BufferAction> {
        let cur = self.buffer_text.trim();
        if cur.is_empty() || !Self::has_enough_chars(cfg, &self.buffer_text) {
            return None;
        }
        if cur == self.last_checked_text.trim() {
            return None;
        }
        if self.ai_busy {
            if cur != self.in_flight_text.trim() {
                self.recheck_pending = true;
            }
            return None;
        }
        self.start_ai(cfg, "check", true, false)
    }

    pub fn current_pinyin_snapshot(&self) -> String {
        if !self.pinyin_aligned || self.pinyin_segments.is_empty() {
            return String::new();
        }
        let seg_total: usize = self.pinyin_segments.iter().map(|(n, _)| *n).sum();
        if seg_total != char_len(&self.buffer_text) {
            return String::new();
        }
        let joined = self
            .pinyin_segments
            .iter()
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if joined.chars().any(|c| c.is_ascii_alphabetic()) {
            joined
        } else {
            String::new()
        }
    }

    fn sync_pinyin_after_trim(&mut self) {
        if !self.pinyin_aligned {
            return;
        }
        let target_len = char_len(&self.buffer_text);
        if target_len == 0 {
            self.pinyin_segments.clear();
            return;
        }
        while let Some(&(n, _)) = self.pinyin_segments.last() {
            let total: usize = self.pinyin_segments.iter().map(|(k, _)| *k).sum();
            if total <= target_len {
                break;
            }
            if total - n >= target_len {
                self.pinyin_segments.pop();
            } else {
                // Partial edit inside a pinyin segment -> stop sending potentially misaligned pinyin
                self.pinyin_aligned = false;
                self.pinyin_segments.clear();
                return;
            }
        }
        let total: usize = self.pinyin_segments.iter().map(|(k, _)| *k).sum();
        if total != target_len {
            self.pinyin_aligned = false;
            self.pinyin_segments.clear();
        }
    }

    pub fn start_ai(
        &mut self,
        cfg: &Config,
        task: &str,
        is_auto: bool,
        auto_commit_on_clean: bool,
    ) -> Option<BufferAction> {
        let snapshot = self.buffer_text.clone();
        if snapshot.trim().is_empty() {
            return None;
        }
        // Hard guard for automatic/standard check: enforce min_chars_for_ai.
        // Manual deep_check (Alt+G) is allowed for any non-empty buffer.
        if (is_auto || task != "deep_check") && !Self::has_enough_chars(cfg, &snapshot) {
            return None;
        }
        if is_auto && task == "check" {
            if snapshot.trim() == self.last_checked_text.trim() {
                return None;
            }
            if self.ai_busy && snapshot.trim() == self.in_flight_text.trim() {
                return None;
            }
        }
        let pinyin = self.current_pinyin_snapshot();
        self.ai_gen += 1;
        self.ai_busy = true;
        self.in_flight_text = snapshot.clone();
        self.in_flight_task = task.to_string();
        self.ai_error.clear();
        self.recheck_pending = false;
        self.auto_commit_on_clean = auto_commit_on_clean;
        Some(BufferAction::TriggerAi {
            gen: self.ai_gen,
            snapshot,
            pinyin,
            task: task.to_string(),
            is_auto,
        })
    }

    pub fn on_ai_done(
        &mut self,
        cfg: &Config,
        gen: u64,
        snapshot: &str,
        task: &str,
        res: Result<AiResult, String>,
    ) -> Vec<BufferAction> {
        let mut actions = Vec::new();
        if gen != self.ai_gen {
            return actions;
        }
        let commit_on_clean = self.auto_commit_on_clean;
        self.auto_commit_on_clean = false;
        self.ai_busy = false;
        self.in_flight_text.clear();
        self.in_flight_task.clear();

        let res = match res {
            Ok(r) => r,
            Err(e) => {
                self.ai_error = e;
                return actions;
            }
        };

        self.ai_error.clear();
        self.ai_has_result = true;
        self.last_checked_text = snapshot.to_string();
        self.checked_prefix_len = char_len(snapshot);
        self.polished_text = res.polished;
        self.model_label = res.model_label;
        self.show_polish = task == "polish";

        let mut raw_list = res.issues;
        if task == "polish"
            && !self.polished_text.is_empty()
            && self.polished_text != snapshot
            && raw_list.is_empty()
        {
            raw_list = build_diff_issues(snapshot, &self.polished_text, "润色", "AI 润色建议");
        }

        let buf_len = char_len(&self.buffer_text);
        self.issues = raw_list
            .into_iter()
            .filter(|iss| {
                iss.start <= iss.end
                    && iss.end <= buf_len
                    && char_slice(&self.buffer_text, iss.start, iss.end) == iss.original
            })
            .collect();
        self.issue_idx = 0;
        self.issue_nav_active = false;

        // If check was triggered by Space and found 0 issues (and user hasn't appended more text),
        // auto-commit immediately!
        if commit_on_clean
            && task == "check"
            && self.issues.is_empty()
            && self.buffer_text == snapshot
        {
            if let Some(a) = self.commit_raw_now() {
                actions.push(a);
            }
            return actions;
        }

        if self.recheck_pending
            && self.buffer_text != snapshot
            && Self::has_enough_chars(cfg, &self.buffer_text)
        {
            self.recheck_pending = false;
            actions.push(BufferAction::ScheduleAutoCheck);
        }
        actions
    }

    pub fn handle_buffer_space(&mut self, cfg: &Config) -> Vec<BufferAction> {
        if self.buffer_text.is_empty() {
            return Vec::new();
        }
        if self.ai_busy {
            // If an auto-check for this exact text is already in flight, upgrade it to auto-commit if clean
            if self.in_flight_text.trim() == self.buffer_text.trim() {
                self.auto_commit_on_clean = true;
            }
            return Vec::new();
        }
        if self.has_pend() {
            if self.issue_nav_active {
                // In Tab review mode: keep original per-issue Space = accept current
                self.inline_accept_current();
                Vec::new()
            } else {
                // Default mode: Space accepts all suggestions and commits immediately
                self.inline_accept_all();
                self.commit_raw_now().into_iter().collect()
            }
        } else if !Self::has_enough_chars(cfg, &self.buffer_text) {
            // Fewer than min_chars_for_ai -> skip AI check and commit directly on Space!
            self.commit_raw_now().into_iter().collect()
        } else if self.ai_has_result
            && self.buffer_text.trim() == self.last_checked_text.trim()
        {
            self.commit_raw_now().into_iter().collect()
        } else {
            // Trigger AI check via Space -> auto-commit if 0 issues!
            self.start_ai(cfg, "check", false, true)
                .into_iter()
                .collect()
        }
    }

    pub fn handle_buffer_enter(&mut self) -> Vec<BufferAction> {
        if self.buffer_text.is_empty() {
            return Vec::new();
        }
        if self.has_pend() && self.issue_nav_active {
            // In Tab review mode: keep original per-issue Enter = skip current
            self.inline_skip_current();
            Vec::new()
        } else {
            // Default mode: Enter commits the raw buffer text directly without applying pending suggestions
            self.commit_raw_now().into_iter().collect()
        }
    }

    pub fn inline_accept_current(&mut self) {
        let pending = self.pending_indices();
        if pending.is_empty() {
            return;
        }
        if !pending.contains(&self.issue_idx) {
            self.issue_idx = pending[0];
        }
        let idx = self.issue_idx;
        let (s, e, orig, repl) = {
            let iss = &self.issues[idx];
            (iss.start, iss.end, iss.original.clone(), iss.suggestion.clone())
        };
        let buf_len = char_len(&self.buffer_text);
        if s <= e && e <= buf_len && char_slice(&self.buffer_text, s, e) == orig {
            let sb = char_to_byte_idx(&self.buffer_text, s);
            let eb = char_to_byte_idx(&self.buffer_text, e);
            self.buffer_text.replace_range(sb..eb, &repl);
            let repl_chars = char_len(&repl);
            let old_span = e - s;
            let delta = repl_chars as isize - old_span as isize;
            self.issues[idx].end = s + repl_chars;
            self.issues[idx].decision = Decision::Accept;
            self.checked_prefix_len = (self.checked_prefix_len as isize + delta).max(0) as usize;
            for (j, other) in self.issues.iter_mut().enumerate() {
                if j != idx && other.start >= e {
                    other.start = (other.start as isize + delta).max(0) as usize;
                    other.end = (other.end as isize + delta).max(0) as usize;
                }
            }
        } else {
            self.issues[idx].decision = Decision::Skip;
        }

        let rem = self.pending_indices();
        if !rem.is_empty() {
            self.issue_idx = rem
                .iter()
                .copied()
                .find(|&i| i > idx)
                .unwrap_or(rem[0]);
        } else {
            self.issue_nav_active = false;
            if self.checked_prefix_len >= char_len(&self.buffer_text) {
                self.last_checked_text = self.buffer_text.clone();
            }
        }
    }

    pub fn inline_skip_current(&mut self) {
        let pending = self.pending_indices();
        if pending.is_empty() {
            return;
        }
        if !pending.contains(&self.issue_idx) {
            self.issue_idx = pending[0];
        }
        let idx = self.issue_idx;
        self.issues[idx].decision = Decision::Skip;

        let rem = self.pending_indices();
        if !rem.is_empty() {
            self.issue_idx = rem
                .iter()
                .copied()
                .find(|&i| i > idx)
                .unwrap_or(rem[0]);
        } else {
            self.issue_nav_active = false;
            if self.checked_prefix_len >= char_len(&self.buffer_text) {
                self.last_checked_text = self.buffer_text.clone();
            }
        }
    }

    pub fn inline_prev_issue(&mut self) {
        let pending = self.pending_indices();
        if pending.is_empty() {
            return;
        }
        if !self.issue_nav_active {
            self.issue_nav_active = true;
            self.issue_idx = *pending.last().unwrap();
            return;
        }
        if let Some(pos) = pending.iter().position(|&i| i == self.issue_idx) {
            self.issue_idx = pending[(pos + pending.len() - 1) % pending.len()];
        } else {
            self.issue_idx = *pending.last().unwrap();
        }
    }

    pub fn inline_next_issue(&mut self) {
        let pending = self.pending_indices();
        if pending.is_empty() {
            return;
        }
        if !self.issue_nav_active {
            self.issue_nav_active = true;
            self.issue_idx = pending[0];
            return;
        }
        if let Some(pos) = pending.iter().position(|&i| i == self.issue_idx) {
            self.issue_idx = pending[(pos + 1) % pending.len()];
        } else {
            self.issue_idx = pending[0];
        }
    }

    pub fn inline_accept_all(&mut self) {
        if !self.has_pend() {
            return;
        }
        let mut order: Vec<usize> = (0..self.issues.len()).collect();
        order.sort_by(|&a, &b| self.issues[b].start.cmp(&self.issues[a].start));
        let mut delta_total: isize = 0;
        for idx in order {
            if self.issues[idx].decision != Decision::Pending {
                continue;
            }
            let (s, e, orig, repl) = (
                self.issues[idx].start,
                self.issues[idx].end,
                self.issues[idx].original.clone(),
                self.issues[idx].suggestion.clone(),
            );
            let buf_len = char_len(&self.buffer_text);
            if s <= e && e <= buf_len && char_slice(&self.buffer_text, s, e) == orig {
                let sb = char_to_byte_idx(&self.buffer_text, s);
                let eb = char_to_byte_idx(&self.buffer_text, e);
                self.buffer_text.replace_range(sb..eb, &repl);
                let repl_chars = char_len(&repl);
                delta_total += repl_chars as isize - (e - s) as isize;
                self.issues[idx].end = s + repl_chars;
                self.issues[idx].decision = Decision::Accept;
            }
        }
        self.checked_prefix_len = (self.checked_prefix_len as isize + delta_total).max(0) as usize;
        self.issues.retain(|i| i.decision == Decision::Pending);
        self.issue_nav_active = false;
        if self.checked_prefix_len >= char_len(&self.buffer_text) {
            self.last_checked_text = self.buffer_text.clone();
        }
    }

    pub fn inline_toggle_polish(&mut self, cfg: &Config) -> Option<BufferAction> {
        let prefix = char_slice(&self.buffer_text, 0, self.checked_prefix_len);
        if self.polished_text.is_empty() || self.polished_text == prefix {
            return self.start_ai(cfg, "polish", false, false);
        }
        self.show_polish = !self.show_polish;
        if self.show_polish {
            let diff_issues = build_diff_issues(&prefix, &self.polished_text, "润色", "AI 润色建议");
            if !diff_issues.is_empty() {
                self.issues = diff_issues;
                self.issue_idx = 0;
                self.issue_nav_active = false;
            }
        }
        None
    }

    pub fn commit_raw_now(&mut self) -> Option<BufferAction> {
        if self.buffer_text.is_empty() {
            return None;
        }
        let text = std::mem::take(&mut self.buffer_text);
        self.ai_gen += 1;
        self.ai_busy = false;
        self.draft_editing = false;
        self.live_preedit.clear();
        self.live_cands.clear();
        self.issues.clear();
        self.issue_nav_active = false;
        self.ai_has_result = false;
        self.ai_error.clear();
        self.checked_prefix_len = 0;
        self.last_checked_text.clear();
        self.in_flight_text.clear();
        self.in_flight_task.clear();
        self.recheck_pending = false;
        self.auto_commit_on_clean = false;
        self.pinyin_segments.clear();
        self.pinyin_aligned = true;
        self.polished_text.clear();
        self.show_polish = false;
        Some(BufferAction::CommitText(text))
    }

    pub fn clear_buffer(&mut self) {
        self.ai_gen += 1;
        self.ai_busy = false;
        self.recheck_pending = false;
        self.auto_commit_on_clean = false;
        self.ai_error.clear();
        self.ai_has_result = false;
        self.checked_prefix_len = 0;
        self.last_checked_text.clear();
        self.in_flight_text.clear();
        self.in_flight_task.clear();
        self.pinyin_segments.clear();
        self.pinyin_aligned = true;
        self.draft_editing = false;
        self.buffer_text.clear();
        self.live_preedit.clear();
        self.live_cands.clear();
        self.issues.clear();
        self.issue_nav_active = false;
        self.polished_text.clear();
        self.show_polish = false;
        self.toast_msg = None;
    }

    fn prune_issues_after_trim(&mut self) {
        let len = char_len(&self.buffer_text);
        self.issues.retain(|i| i.end <= len);
        self.checked_prefix_len = self.checked_prefix_len.min(len);
        if !self.issues.is_empty() {
            self.issue_idx = self.issue_idx.min(self.issues.len() - 1);
        } else {
            self.issue_nav_active = false;
        }
    }

    fn trim_trailing_word(&mut self) {
        let chars: Vec<char> = self.buffer_text.chars().collect();
        if chars.is_empty() {
            return;
        }
        let last = *chars.last().unwrap();
        let mut keep = chars.len() - 1;
        if last.is_whitespace() {
            while keep > 0 && chars[keep - 1].is_whitespace() {
                keep -= 1;
            }
        } else if last.is_ascii_alphanumeric() || last == '_' {
            while keep > 0 && (chars[keep - 1].is_ascii_alphanumeric() || chars[keep - 1] == '_') {
                keep -= 1;
            }
        } else if ('\u{4e00}'..='\u{9fff}').contains(&last) {
            if keep > 0 && ('\u{4e00}'..='\u{9fff}').contains(&chars[keep - 1]) {
                keep -= 1;
            }
        }
        self.buffer_text = chars[..keep].iter().collect();
    }

    pub fn render_snapshot(&mut self) -> RenderSnapshot {
        if let Some(ref toast) = self.toast_msg {
            return RenderSnapshot {
                visible: true,
                editing: false,
                badge_text: toast.clone(),
                badge_tone: StatusTone::Green,
                count_text: String::new(),
                ai_status_text: String::new(),
                ai_status_tone: StatusTone::Green,
                model_label: String::new(),
                spans: Vec::new(),
                cands: Vec::new(),
                sel: 0,
                page: 0,
                has_next: false,
            };
        }

        let visible = !self.buffer_text.is_empty()
            || !self.live_preedit.is_empty()
            || !self.live_cands.is_empty()
            || self.ai_busy
            || self.draft_editing;

        let (badge_text, badge_tone) = if self.draft_editing {
            ("● 编辑缓冲".to_string(), StatusTone::Green)
        } else if !self.live_preedit.is_empty() {
            ("● 输入中".to_string(), StatusTone::Accent)
        } else {
            ("● 缓冲中".to_string(), StatusTone::Accent)
        };

        let pending = self.pending_indices();
        let (ai_status_text, ai_status_tone) = if self.draft_editing {
            ("· Rime 直入，Esc 返回".to_string(), StatusTone::Green)
        } else if self.ai_busy {
            let busy_txt = if self.in_flight_task == "deep_check" {
                "· 深度精校中…"
            } else if self.in_flight_task == "polish" {
                "· AI 润色中…"
            } else {
                "· AI 查错中…"
            };
            (busy_txt.to_string(), StatusTone::Yellow)
        } else if !self.ai_error.is_empty() {
            let short: String = self.ai_error.chars().take(30).collect();
            (format!("· AI 异常: {short}"), StatusTone::Red)
        } else if !self.ai_has_result {
            (String::new(), StatusTone::Muted)
        } else if pending.is_empty() {
            if !self.issues.is_empty() {
                ("· 已处理全部建议".to_string(), StatusTone::Green)
            } else {
                ("· 无错别字".to_string(), StatusTone::Green)
            }
        } else {
            if !pending.contains(&self.issue_idx) {
                self.issue_idx = pending[0];
            }
            let tag = if self.show_polish { "润色" } else { "待处理" };
            if self.issue_nav_active {
                let pos = pending
                    .iter()
                    .position(|&i| i == self.issue_idx)
                    .unwrap_or(0)
                    + 1;
                (
                    format!("· 逐条{tag} {pos}/{}", pending.len()),
                    StatusTone::Yellow,
                )
            } else {
                (
                    format!("· {tag} {} 处", pending.len()),
                    StatusTone::Yellow,
                )
            }
        };

        let mut spans = Vec::new();
        if !self.buffer_text.is_empty() {
            if !self.draft_editing && !self.issues.is_empty() {
                let chars: Vec<char> = self.buffer_text.chars().collect();
                let mut cursor = 0usize;
                for (idx, iss) in self.issues.iter().enumerate() {
                    let (s, e) = (iss.start, iss.end);
                    if s < cursor || e > chars.len() {
                        continue;
                    }
                    let slice_str: String = chars[s..e].iter().collect();
                    if iss.decision == Decision::Pending && slice_str != iss.original {
                        continue;
                    }
                    if s > cursor {
                        spans.push(StyledSpan {
                            text: chars[cursor..s].iter().collect(),
                            style: SpanStyle::Normal,
                        });
                    }
                    match iss.decision {
                        Decision::Pending => {
                            let is_cur = self.issue_nav_active && idx == self.issue_idx;
                            if is_cur {
                                spans.push(StyledSpan {
                                    text: "▸".to_string(),
                                    style: SpanStyle::CurArrow,
                                });
                            }
                            if !iss.original.is_empty() {
                                spans.push(StyledSpan {
                                    text: iss.original.clone(),
                                    style: if is_cur {
                                        SpanStyle::DelCur
                                    } else {
                                        SpanStyle::DelPend
                                    },
                                });
                            }
                            if !iss.suggestion.is_empty() {
                                spans.push(StyledSpan {
                                    text: iss.suggestion.clone(),
                                    style: if is_cur {
                                        SpanStyle::AddCur
                                    } else {
                                        SpanStyle::AddPend
                                    },
                                });
                            }
                        }
                        Decision::Accept => {
                            spans.push(StyledSpan {
                                text: slice_str,
                                style: SpanStyle::Accepted,
                            });
                        }
                        Decision::Skip => {
                            spans.push(StyledSpan {
                                text: slice_str,
                                style: SpanStyle::Normal,
                            });
                        }
                    }
                    cursor = e;
                }
                if cursor < chars.len() {
                    spans.push(StyledSpan {
                        text: chars[cursor..].iter().collect(),
                        style: SpanStyle::Normal,
                    });
                }
            } else {
                spans.push(StyledSpan {
                    text: self.buffer_text.clone(),
                    style: SpanStyle::Normal,
                });
            }
        }
        if !self.draft_editing && !self.live_preedit.is_empty() {
            spans.push(StyledSpan {
                text: self.live_preedit.clone(),
                style: SpanStyle::Preedit,
            });
        }

        RenderSnapshot {
            visible,
            editing: self.draft_editing,
            badge_text,
            badge_tone,
            count_text: format!("{} 字", char_len(&self.buffer_text)),
            ai_status_text,
            ai_status_tone,
            model_label: self.model_label.clone(),
            spans,
            cands: if self.draft_editing {
                Vec::new()
            } else {
                self.live_cands.clone()
            },
            sel: self.live_sel,
            page: self.live_page,
            has_next: self.live_has_next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::Issue;

    #[test]
    fn test_space_enter_tab_esc_state_machine() {
        let cfg = Config::default();
        let mut st = BufferState::default();
        let acts = st.handle_event(
            &cfg,
            IpcEvent::Append {
                text: "我门明天去开回。".to_string(),
                auto_check: false,
            },
        );
        assert!(acts.contains(&BufferAction::ScheduleAutoCheck));

        // Simulate AI check done with 2 issues
        let trigger = st.fire_auto_check(&cfg).unwrap();
        let gen = match trigger {
            BufferAction::TriggerAi { gen, .. } => gen,
            _ => panic!("expected TriggerAi"),
        };
        let res = AiResult {
            issues: vec![
                Issue {
                    original: "我门".into(),
                    suggestion: "我们".into(),
                    issue_type: "错别字".into(),
                    reason: "同音".into(),
                    start: 0,
                    end: 2,
                    decision: Decision::Pending,
                },
                Issue {
                    original: "开回".into(),
                    suggestion: "开会".into(),
                    issue_type: "错别字".into(),
                    reason: "同音".into(),
                    start: 5,
                    end: 7,
                    decision: Decision::Pending,
                },
            ],
            polished: "我们明天去开会。".into(),
            used_mock: true,
            reused_conn: false,
            latency_ms: 10,
            model_label: "mock".into(),
        };
        st.on_ai_done(&cfg, gen, "我门明天去开回。", "check", Ok(res.clone()));
        assert!(!st.issue_nav_active);

        // 1) Default mode (no Tab pressed): Space accepts ALL suggestions and commits immediately
        let mut st_space = st.clone();
        let sp_acts = st_space.handle_event(&cfg, IpcEvent::BufSpace);
        assert_eq!(sp_acts, vec![BufferAction::CommitText("我们明天去开会。".into())]);
        assert!(st_space.buffer_text.is_empty());

        // 2) Default mode (no Tab pressed): Enter commits RAW original text directly
        let mut st_enter = st.clone();
        let ent_acts = st_enter.handle_event(&cfg, IpcEvent::BufEnter);
        assert_eq!(ent_acts, vec![BufferAction::CommitText("我门明天去开回。".into())]);
        assert!(st_enter.buffer_text.is_empty());

        // 3) Tab enters per-issue review mode: first Tab focuses issue 0, second Tab moves to issue 1
        st.handle_event(&cfg, IpcEvent::BufTab);
        assert!(st.issue_nav_active);
        assert_eq!(st.issue_idx, 0);
        st.handle_event(&cfg, IpcEvent::BufTab);
        assert_eq!(st.issue_idx, 1);

        // In Tab review mode: Space accepts issue 1 ("开回" -> "开会") and jumps back to remaining issue 0
        let acts = st.handle_event(&cfg, IpcEvent::BufSpace);
        assert!(acts.is_empty());
        assert_eq!(st.buffer_text, "我门明天去开会。");
        assert_eq!(st.issue_idx, 0);

        // Enter skips issue 0 (keeps "我门"), now 0 pending and exits review mode
        let acts = st.handle_event(&cfg, IpcEvent::BufEnter);
        assert!(acts.is_empty());
        assert!(!st.has_pend());
        assert!(!st.issue_nav_active);

        // Next Space commits the user-reviewed text!
        let acts = st.handle_event(&cfg, IpcEvent::BufSpace);
        assert_eq!(acts, vec![BufferAction::CommitText("我门明天去开会。".into())]);
        assert!(st.buffer_text.is_empty());

        // Clear via Esc
        st.handle_event(
            &cfg,
            IpcEvent::Append {
                text: "测试清空".into(),
                auto_check: false,
            },
        );
        let acts = st.handle_event(&cfg, IpcEvent::Clear);
        assert_eq!(acts, vec![BufferAction::Hide]);
        assert!(st.buffer_text.is_empty());
    }

    #[test]
    fn test_min_chars_guard_and_space_auto_commit() {
        let mut cfg = Config::default();
        cfg.min_chars_for_ai = 4;
        let mut st = BufferState::default();

        // 1. Fewer than min_chars_for_ai (2 chars + punct): never checks in ANY state; Space commits directly!
        let acts = st.handle_event(
            &cfg,
            IpcEvent::Append {
                text: "好的。".into(),
                auto_check: true,
            },
        );
        assert!(!acts.contains(&BufferAction::ScheduleAutoCheck));
        assert!(st.fire_auto_check(&cfg).is_none());
        assert!(st.handle_event(&cfg, IpcEvent::Check).is_empty());
        assert!(!st.ai_busy);

        let sp_acts = st.handle_event(&cfg, IpcEvent::BufSpace);
        assert_eq!(sp_acts, vec![BufferAction::CommitText("好的。".into())]);
        assert!(st.buffer_text.is_empty());

        // 2. Enough chars + Space triggers check -> 0 issues -> auto-commits immediately!
        st.handle_event(
            &cfg,
            IpcEvent::Append {
                text: "今天天气真不错".into(),
                auto_check: false,
            },
        );
        let sp_acts = st.handle_event(&cfg, IpcEvent::BufSpace);
        let gen = match sp_acts.as_slice() {
            [BufferAction::TriggerAi { gen, task, is_auto, .. }] => {
                assert_eq!(task, "check");
                assert!(!is_auto);
                *gen
            }
            other => panic!("expected TriggerAi, got {other:?}"),
        };
        let clean_res = AiResult {
            issues: vec![],
            polished: "今天天气真不错".into(),
            used_mock: true,
            reused_conn: false,
            latency_ms: 10,
            model_label: "mock".into(),
        };
        let done_acts = st.on_ai_done(&cfg, gen, "今天天气真不错", "check", Ok(clean_res.clone()));
        assert_eq!(done_acts, vec![BufferAction::CommitText("今天天气真不错".into())]);
        assert!(st.buffer_text.is_empty());

        // 3. Auto-check via punctuation -> 0 issues -> does NOT interrupt typing (no auto-commit)
        st.handle_event(
            &cfg,
            IpcEvent::Append {
                text: "今天天气真不错。".into(),
                auto_check: false,
            },
        );
        let trig = st.fire_auto_check(&cfg).unwrap();
        let gen2 = match trig {
            BufferAction::TriggerAi { gen, .. } => gen,
            _ => panic!("expected TriggerAi"),
        };
        let done_acts2 = st.on_ai_done(&cfg, gen2, "今天天气真不错。", "check", Ok(clean_res.clone()));
        assert!(done_acts2.is_empty());
        assert_eq!(st.buffer_text, "今天天气真不错。");

        // 4. Space pressed while punctuation auto-check is STILL in-flight -> upgrades to auto-commit on clean!
        st.clear_buffer();
        st.handle_event(
            &cfg,
            IpcEvent::Append {
                text: "一切都非常顺利。".into(),
                auto_check: false,
            },
        );
        let trig3 = st.fire_auto_check(&cfg).unwrap();
        let gen3 = match trig3 {
            BufferAction::TriggerAi { gen, .. } => gen,
            _ => panic!("expected TriggerAi"),
        };
        assert!(st.handle_event(&cfg, IpcEvent::BufSpace).is_empty());
        let done_acts3 = st.on_ai_done(&cfg, gen3, "一切都非常顺利。", "check", Ok(clean_res));
        assert_eq!(done_acts3, vec![BufferAction::CommitText("一切都非常顺利。".into())]);
        assert!(st.buffer_text.is_empty());
    }
}
