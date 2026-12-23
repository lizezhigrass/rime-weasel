use crate::config::{resolve_provider, Config, ModelProfile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use similar::{ChangeTag, TextDiff};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Pending,
    Accept,
    Skip,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Issue {
    pub original: String,
    pub suggestion: String,
    #[serde(rename = "type", default = "default_issue_type")]
    pub issue_type: String,
    #[serde(default)]
    pub reason: String,
    /// Unicode character-level 0-based inclusive start index
    pub start: usize,
    /// Unicode character-level 0-based exclusive end index
    pub end: usize,
    #[serde(default = "default_decision")]
    pub decision: Decision,
}

fn default_issue_type() -> String {
    "错别字".to_string()
}
fn default_decision() -> Decision {
    Decision::Pending
}

#[derive(Debug, Clone)]
pub struct AiResult {
    pub issues: Vec<Issue>,
    pub polished: String,
    pub used_mock: bool,
    pub reused_conn: bool,
    pub latency_ms: u64,
    pub model_label: String,
}

pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

pub fn char_slice(s: &str, start: usize, end: usize) -> String {
    if start >= end {
        return String::new();
    }
    s.chars().skip(start).take(end - start).collect()
}

pub fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or_else(|| s.len())
}

pub fn find_chars(haystack: &str, needle: &str, from_char: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let start_byte = char_to_byte_idx(haystack, from_char);
    if start_byte > haystack.len() {
        return None;
    }
    let rel = haystack[start_byte..].find(needle)?;
    Some(haystack[..start_byte + rel].chars().count())
}

pub fn extract_json_object(raw: &str) -> Result<Value, String> {
    let mut s = raw.trim().to_string();
    // Strip markdown code fence if present
    if let Some(fence_start) = s.find("```") {
        let after = &s[fence_start + 3..];
        let body_start = after.find('\n').map(|i| i + 1).unwrap_or(0);
        if let Some(fence_end) = after[body_start..].find("```") {
            s = after[body_start..body_start + fence_end].trim().to_string();
        }
    }
    if let Ok(v) = serde_json::from_str::<Value>(&s) {
        if v.is_object() {
            return Ok(v);
        }
    }
    if let (Some(first), Some(last)) = (s.find('{'), s.rfind('}')) {
        if last > first {
            if let Ok(v) = serde_json::from_str::<Value>(&s[first..=last]) {
                if v.is_object() {
                    return Ok(v);
                }
            }
        }
    }
    Err("AI 返回内容无法解析为 JSON".to_string())
}

pub fn build_diff_issues(original: &str, revised: &str, kind: &str, reason: &str) -> Vec<Issue> {
    if original.is_empty() || revised.is_empty() || original == revised {
        return Vec::new();
    }
    let diff = TextDiff::from_chars(original, revised);
    let mut out: Vec<Issue> = Vec::new();
    let mut orig_pos = 0usize;

    let mut cur_orig = String::new();
    let mut cur_sugg = String::new();
    let mut cur_start = 0usize;
    let mut in_change = false;

    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Equal => {
                if in_change {
                    out.push(Issue {
                        original: std::mem::take(&mut cur_orig),
                        suggestion: std::mem::take(&mut cur_sugg),
                        issue_type: kind.to_string(),
                        reason: reason.to_string(),
                        start: cur_start,
                        end: orig_pos,
                        decision: Decision::Pending,
                    });
                    in_change = false;
                }
                orig_pos += change.value().chars().count();
            }
            ChangeTag::Delete => {
                if !in_change {
                    cur_start = orig_pos;
                    in_change = true;
                }
                cur_orig.push_str(change.value());
                orig_pos += change.value().chars().count();
            }
            ChangeTag::Insert => {
                if !in_change {
                    cur_start = orig_pos;
                    in_change = true;
                }
                cur_sugg.push_str(change.value());
            }
        }
    }
    if in_change {
        out.push(Issue {
            original: cur_orig,
            suggestion: cur_sugg,
            issue_type: kind.to_string(),
            reason: reason.to_string(),
            start: cur_start,
            end: orig_pos,
            decision: Decision::Pending,
        });
    }
    out
}

pub fn normalize_issues(text: &str, raw_issues: Option<&Value>) -> Vec<Issue> {
    let Some(arr) = raw_issues.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let text_chars = char_len(text);
    let mut result: Vec<Issue> = Vec::new();
    let mut used_spans: Vec<(usize, usize)> = Vec::new();
    let mut search_cursor = 0usize;

    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let orig = obj
            .get("original")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let sugg = obj
            .get("suggestion")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if orig.is_empty() || orig == sugg {
            continue;
        }
        let s_opt = obj.get("start").and_then(|v| v.as_u64()).map(|n| n as usize);
        let e_opt = obj.get("end").and_then(|v| v.as_u64()).map(|n| n as usize);

        let (start, end) = match (s_opt, e_opt) {
            (Some(s), Some(e)) if s < e && e <= text_chars && char_slice(text, s, e) == orig => {
                (s, e)
            }
            _ => {
                let pos = find_chars(text, &orig, search_cursor)
                    .or_else(|| find_chars(text, &orig, 0));
                let Some(p) = pos else {
                    continue;
                };
                (p, p + char_len(&orig))
            }
        };

        if used_spans.iter().any(|&(us, ue)| !(end <= us || start >= ue)) {
            continue;
        }
        used_spans.push((start, end));
        search_cursor = search_cursor.max(end);

        let issue_type = obj
            .get("type")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("错别字")
            .to_string();
        let reason = obj
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        result.push(Issue {
            original: orig,
            suggestion: sugg,
            issue_type,
            reason,
            start,
            end,
            decision: Decision::Pending,
        });
    }

    result.sort_by_key(|x| (x.start, x.end));
    result
}

pub fn apply_issues(text: &str, issues: &[Issue], accept_all: bool) -> String {
    if issues.is_empty() {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for iss in issues {
        if iss.start < cursor || iss.end > chars.len() {
            continue;
        }
        for &c in &chars[cursor..iss.start] {
            out.push(c);
        }
        if accept_all || iss.decision == Decision::Accept {
            out.push_str(&iss.suggestion);
        } else {
            for &c in &chars[iss.start..iss.end] {
                out.push(c);
            }
        }
        cursor = iss.end;
    }
    for &c in &chars[cursor..] {
        out.push(c);
    }
    out
}

const MOCK_RULES: &[(&str, &str, &str, &str)] = &[
    ("在次", "再次", "错别字", "表示“又一次”，应为“再”"),
    ("在见", "再见", "错别字", "常见固定搭配，应为“再见”"),
    ("在来", "再来", "错别字", "表示重复动作，应为“再”"),
    ("在说", "再说", "错别字", "表示补充或推迟，应为“再说”"),
    ("做业", "作业", "错别字", "固定词组应为“作业”"),
    ("工做", "工作", "错别字", "固定词组应为“工作”"),
    ("已后", "以后", "错别字", "时间方位应为“以后”"),
    ("已前", "以前", "错别字", "时间方位应为“以前”"),
    ("以经", "已经", "错别字", "副词应为“已经”"),
    ("必需要", "必须要", "错别字", "动词副词用法应为“必须”"),
    ("因该", "应该", "错别字", "固定词组应为“应该”"),
    ("帐号", "账号", "用词", "规范用字建议为“账号”"),
    ("登陆", "登录", "用词", "进入系统/账号应用“登录”"),
    ("迫不急待", "迫不及待", "错别字", "成语应为“迫不及待”"),
    ("跑的快", "跑得快", "错别字", "动作程度补语应用“得”"),
    ("仔细的看", "仔细地看", "错别字", "修饰动词应用“地”"),
    ("慢慢的走", "慢慢地走", "错别字", "修饰动词应用“地”"),
    ("哪么", "那么", "错别字", "连词/代词应为“那么”"),
];

pub fn run_mock_check(text: &str, task: &str) -> AiResult {
    thread::sleep(Duration::from_millis(180));
    let mut raw = Vec::new();
    for &(pat, repl, typ, reason) in MOCK_RULES {
        let mut from = 0usize;
        while let Some(pos) = find_chars(text, pat, from) {
            let end = pos + char_len(pat);
            raw.push(json!({
                "original": pat,
                "suggestion": repl,
                "type": typ,
                "reason": format!("[演示模式] {reason}"),
                "start": pos,
                "end": end
            }));
            from = end;
        }
    }
    let val = Value::Array(raw);
    let norm = normalize_issues(text, Some(&val));
    let mut polished = apply_issues(text, &norm, true);
    if task == "polish"
        && polished == text
        && !text.ends_with('。')
        && !text.ends_with('！')
        && !text.ends_with('？')
    {
        polished.push('。');
    }
    AiResult {
        issues: norm,
        polished,
        used_mock: true,
        reused_conn: false,
        latency_ms: 180,
        model_label: "本地演示 Mock（未填 API Key）".to_string(),
    }
}

#[derive(Clone)]
pub struct AiClient {
    agent: ureq::Agent,
    warm_hosts: Arc<Mutex<HashMap<String, Instant>>>,
    prewarm_attempts: Arc<Mutex<HashMap<String, Instant>>>,
}

impl Default for AiClient {
    fn default() -> Self {
        Self::new()
    }
}

impl AiClient {
    pub fn new() -> Self {
        let tls = native_tls::TlsConnector::new().expect("native-tls init");
        let agent = ureq::AgentBuilder::new()
            .tls_connector(Arc::new(tls))
            .max_idle_connections(8)
            .max_idle_connections_per_host(4)
            .timeout_connect(Duration::from_secs(8))
            .build();
        Self {
            agent,
            warm_hosts: Arc::new(Mutex::new(HashMap::new())),
            prewarm_attempts: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn host_key(api_base: &str) -> String {
        let s = api_base.trim();
        if let Some(idx) = s.find("://") {
            let rest = &s[idx + 3..];
            let host_end = rest.find('/').unwrap_or(rest.len());
            format!("{}{}", &s[..idx + 3], &rest[..host_end]).to_ascii_lowercase()
        } else {
            s.to_ascii_lowercase()
        }
    }

    /// Background TLS + HTTP keep-alive connection pre-warm.
    pub fn prewarm(&self, api_base: &str) {
        if api_base.trim().is_empty() {
            return;
        }
        let hkey = Self::host_key(api_base);
        let now = Instant::now();
        {
            if let Ok(wh) = self.warm_hosts.lock() {
                if let Some(t) = wh.get(&hkey) {
                    if now.duration_since(*t) < Duration::from_secs(90) {
                        return;
                    }
                }
            }
            if let Ok(mut pa) = self.prewarm_attempts.lock() {
                if let Some(t) = pa.get(&hkey) {
                    if now.duration_since(*t) < Duration::from_secs(25) {
                        return;
                    }
                }
                pa.insert(hkey.clone(), now);
            }
        }

        let agent = self.agent.clone();
        let warm_hosts = self.warm_hosts.clone();
        let url = format!("{}/models", api_base.trim_end_matches('/'));
        thread::spawn(move || {
            let resp = agent
                .head(&url)
                .timeout(Duration::from_secs(5))
                .call();
            // Even a 401/404/405 keeps the TLS socket pooled in ureq's connection pool!
            if resp.is_ok() || matches!(resp, Err(ureq::Error::Status(_, _))) {
                if let Ok(mut wh) = warm_hosts.lock() {
                    wh.insert(hkey, Instant::now());
                }
            }
        });
    }

    pub fn call_ai(
        &self,
        text: &str,
        cfg: &Config,
        task: &str,
        profile_override: Option<&ModelProfile>,
        effort_override: Option<&str>,
    ) -> Result<AiResult, String> {
        let provider = resolve_provider(cfg, task, profile_override, effort_override);
        if (provider.resolved_api_key.is_empty() && !provider.is_local)
            || provider.api_base.is_empty()
            || provider.model.is_empty()
        {
            if cfg.mock_mode_when_no_key {
                return Ok(run_mock_check(text, task));
            }
            return Err("尚未配置 AI API Base / Model / API Key，请点击“⚙”进行设置。".to_string());
        }

        let url = format!("{}/chat/completions", provider.api_base.trim_end_matches('/'));
        let hkey = Self::host_key(&provider.api_base);
        let was_warm = self
            .warm_hosts
            .lock()
            .ok()
            .and_then(|m| m.get(&hkey).copied())
            .map(|t| Instant::now().duration_since(t) < Duration::from_secs(110))
            .unwrap_or(false);

        let sys_prompt = if task == "polish" {
            cfg.polish_system_prompt.as_str()
        } else {
            cfg.check_system_prompt.as_str()
        };
        let user_content = format!(
            "请{}以下文本：\n{}",
            if task == "polish" {
                "润色并检查"
            } else {
                "检查"
            },
            text
        );

        let sent_effort = if !provider.reasoning_effort.is_empty()
            && provider.reasoning_effort != "default"
        {
            Some(provider.reasoning_effort.clone())
        } else {
            None
        };

        let mut payload = json!({
            "model": provider.model,
            "temperature": provider.temperature,
            "messages": [
                {"role": "system", "content": sys_prompt},
                {"role": "user", "content": user_content},
            ]
        });
        if let Some(ref ef) = sent_effort {
            if let Some(obj) = payload.as_object_mut() {
                obj.insert("reasoning_effort".to_string(), Value::String(ef.clone()));
            }
        }

        let auth_header = if !provider.resolved_api_key.is_empty() {
            format!("Bearer {}", provider.resolved_api_key)
        } else {
            "Bearer ollama".to_string()
        };
        let timeout = Duration::from_secs_f64(provider.timeout_sec.max(2.0));
        let t0 = Instant::now();

        let do_post = |pl: &Value| -> Result<(u16, String), String> {
            let res = self
                .agent
                .post(&url)
                .timeout(timeout)
                .set("Content-Type", "application/json")
                .set("Accept", "application/json")
                .set("Connection", "keep-alive")
                .set("Authorization", &auth_header)
                .send_json(pl.clone());
            match res {
                Ok(resp) => {
                    let status = resp.status();
                    let body = resp.into_string().unwrap_or_default();
                    Ok((status, body))
                }
                Err(ureq::Error::Status(code, resp)) => {
                    let body = resp.into_string().unwrap_or_default();
                    Ok((code, body))
                }
                Err(ureq::Error::Transport(e)) => Err(format!("请求 AI 失败: {e}")),
            }
        };

        let mut effort_ignored = false;
        let (mut status, mut body) = do_post(&payload)?;
        if status == 400 && sent_effort.is_some() {
            let bl = body.to_ascii_lowercase();
            if bl.contains("reasoning")
                || bl.contains("unknown")
                || bl.contains("invalid")
                || bl.contains("not support")
                || bl.contains("unrecognized")
            {
                if let Some(obj) = payload.as_object_mut() {
                    obj.remove("reasoning_effort");
                }
                effort_ignored = true;
                let retry = do_post(&payload)?;
                status = retry.0;
                body = retry.1;
            }
        }
        if status >= 400 {
            let snippet: String = body.chars().take(320).collect();
            return Err(format!("API HTTP {status}: {snippet}"));
        }

        if let Ok(mut wh) = self.warm_hosts.lock() {
            wh.insert(hkey, Instant::now());
        }

        let latency_ms = t0.elapsed().as_millis() as u64;
        let data: Value =
            serde_json::from_str(&body).map_err(|e| format!("响应 JSON 解析失败: {e}"))?;
        let content = data
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "API 响应缺少 choices[0].message.content".to_string())?;
        let parsed = extract_json_object(content)?;
        let issues = normalize_issues(text, parsed.get("issues"));
        let polished_raw = parsed
            .get("polished")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let polished = if polished_raw.is_empty() {
            apply_issues(text, &issues, true)
        } else {
            polished_raw
        };

        let mut tags = Vec::new();
        tags.push(if was_warm {
            "复用连接".to_string()
        } else {
            "新建连接".to_string()
        });
        if let Some(ref ef) = sent_effort {
            if effort_ignored {
                tags.push("已忽略思考参数".to_string());
            } else {
                tags.push(format!("思考:{ef}"));
            }
        }
        let model_label = format!("{}·{} ({latency_ms}ms)", provider.model, tags.join("·"));

        Ok(AiResult {
            issues,
            polished,
            used_mock: false,
            reused_conn: was_warm,
            latency_ms,
            model_label,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cjk_char_indexing_and_apply() {
        let text = "我门明天去开回。";
        let raw = json!([
            {"original": "我门", "suggestion": "我们", "type": "错别字", "reason": "同音", "start": 0, "end": 2},
            {"original": "开回", "suggestion": "开会", "type": "错别字", "reason": "同音", "start": 5, "end": 7}
        ]);
        let norm = normalize_issues(text, Some(&raw));
        assert_eq!(norm.len(), 2);
        assert_eq!(norm[0].start, 0);
        assert_eq!(norm[0].end, 2);
        assert_eq!(norm[1].start, 5);
        assert_eq!(norm[1].end, 7);
        let applied = apply_issues(text, &norm, true);
        assert_eq!(applied, "我们明天去开会。");
    }

    #[test]
    fn test_diff_issues_polish() {
        let orig = "我门明天去开回";
        let rev = "我们明天去开会吧";
        let issues = build_diff_issues(orig, rev, "润色", "优化");
        assert!(!issues.is_empty());
        assert_eq!(apply_issues(orig, &issues, true), rev);
    }

    #[test]
    fn test_extract_json_fenced() {
        let raw = "```json\n{\"issues\":[],\"polished\":\"你好\"}\n```";
        let v = extract_json_object(raw).unwrap();
        assert_eq!(v["polished"].as_str(), Some("你好"));
    }
}
