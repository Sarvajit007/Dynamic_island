use crate::events::AiLimitItem;
use chrono::{DateTime, Duration as ChronoDur, Local, NaiveDate, TimeZone, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLAUDE_5H_REF_TOKENS: f32 = 500_000.0;
const GEMINI_DAILY_REQ_LIMIT: f32 = 1_000.0;
const MAX_FILES_PER_PROVIDER: usize = 40;
const MAX_FILE_READ_BYTES: usize = 8 * 1024 * 1024;
const OAUTH_CACHE_TTL_SECS: u64 = 300;
const AGY_CACHE_TTL_SECS: u64 = 60;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone)]
struct OAuthCacheEntry {
    fetched_at_secs: u64,
    used_pct: f32,
    resets_at_secs: Option<u64>,
    window_label: String,
}

fn oauth_cache() -> &'static Mutex<Option<OAuthCacheEntry>> {
    static CELL: OnceLock<Mutex<Option<OAuthCacheEntry>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

fn agy_cache() -> &'static Mutex<Option<(u64, Vec<AiLimitItem>)>> {
    static CELL: OnceLock<Mutex<Option<(u64, Vec<AiLimitItem>)>>> = OnceLock::new();
    CELL.get_or_init(|| Mutex::new(None))
}

fn find_binary_path(names: &[&str], extra_localappdata: Option<&str>) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let p = dir.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    if let Some(rel) = extra_localappdata {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let p = PathBuf::from(local).join(rel);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn user_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn binary_on_path(names: &[&str]) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            if dir.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

fn extra_cli_exists(home: Option<&Path>, rels: &[&str]) -> bool {
    if let Some(h) = home {
        for r in rels {
            if h.join(r).is_file() {
                return true;
            }
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let npm = PathBuf::from(appdata).join("npm");
        for r in rels {
            if let Some(fname) = Path::new(r).file_name() {
                if npm.join(fname).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn format_reset_countdown(secs_remaining: i64) -> String {
    if secs_remaining <= 0 {
        return "Reset".to_string();
    }
    let mins = (secs_remaining + 59) / 60;
    if mins < 60 {
        return format!("Resets in {}m", mins.max(1));
    }
    let hrs = mins / 60;
    let rem_m = mins % 60;
    if hrs < 24 {
        if rem_m == 0 {
            format!("Resets in {}h", hrs)
        } else {
            format!("Resets in {}h {}m", hrs, rem_m)
        }
    } else {
        let days = hrs / 24;
        let rem_h = hrs % 24;
        if rem_h == 0 {
            format!("Resets in {}d", days)
        } else {
            format!("Resets in {}d {}h", days, rem_h)
        }
    }
}

pub fn format_window_minutes(mins: i64) -> String {
    if mins <= 0 {
        return "Quota".to_string();
    }
    if mins >= 10_080 {
        let weeks = (mins + 5040) / 10_080;
        if weeks == 1 {
            "Weekly".to_string()
        } else {
            format!("{} weeks", weeks)
        }
    } else if mins >= 1_440 {
        let days = (mins + 720) / 1_440;
        if days == 1 {
            "Daily".to_string()
        } else {
            format!("{} days", days)
        }
    } else if mins >= 60 {
        let hrs = (mins + 30) / 60;
        format!("{} hours", hrs)
    } else {
        format!("{} min", mins)
    }
}

pub fn fmt_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{}k", (tokens + 500) / 1_000)
    } else {
        tokens.to_string()
    }
}

fn collect_recent_files(
    root: &Path,
    exts: &[&str],
    max_age_secs: Option<u64>,
    limit: usize,
) -> Vec<PathBuf> {
    if !root.is_dir() {
        return Vec::new();
    }
    let mut stack = vec![root.to_path_buf()];
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let cutoff = max_age_secs.and_then(|s| SystemTime::now().checked_sub(Duration::from_secs(s)));

    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                let name_low = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_lowercase();
                if !exts.iter().any(|e| name_low.ends_with(e)) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                if let Some(cut) = cutoff {
                    if modified < cut {
                        continue;
                    }
                }
                found.push((modified, p));
            }
        }
    }

    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(limit).map(|(_, p)| p).collect()
}

fn read_tail_text(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len as usize > MAX_FILE_READ_BYTES {
        let _ = f.seek(SeekFrom::End(-(MAX_FILE_READ_BYTES as i64)));
    }
    let mut buf = Vec::with_capacity((len as usize).min(MAX_FILE_READ_BYTES));
    f.read_to_end(&mut buf).ok()?;
    let s = String::from_utf8_lossy(&buf);
    if len as usize > MAX_FILE_READ_BYTES {
        // Drop potentially truncated first line
        if let Some(pos) = s.find('\n') {
            return Some(s[pos + 1..].to_string());
        }
    }
    Some(s.into_owned())
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct CodexRateSnapshot {
    pub used_percent: f64,
    pub window_minutes: i64,
    pub resets_at: i64,
    pub total_tokens: u64,
    pub plan_type: String,
}

pub fn parse_codex_session_jsonl(content: &str) -> Option<CodexRateSnapshot> {
    let mut latest: Option<CodexRateSnapshot> = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.contains("token_count") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(payload) = v.get("payload") else {
            continue;
        };
        if payload.get("type").and_then(|x| x.as_str()) != Some("token_count") {
            continue;
        }
        let total_tokens = payload
            .get("info")
            .and_then(|i| i.get("total_token_usage"))
            .and_then(|t| t.get("total_tokens"))
            .and_then(|n| n.as_u64())
            .unwrap_or(0);

        if let Some(rl) = payload.get("rate_limits") {
            let plan_type = rl
                .get("plan_type")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let window_obj = rl
                .get("primary")
                .filter(|x| x.is_object())
                .or_else(|| rl.get("secondary").filter(|x| x.is_object()));
            if let Some(p) = window_obj {
                if let Some(used_percent) = p.get("used_percent").and_then(|x| x.as_f64()) {
                    let window_minutes = p
                        .get("window_minutes")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(300);
                    let resets_at = p.get("resets_at").and_then(|x| x.as_i64()).unwrap_or(0);
                    latest = Some(CodexRateSnapshot {
                        used_percent,
                        window_minutes,
                        resets_at,
                        total_tokens,
                        plan_type,
                    });
                }
            }
        }
    }
    latest
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ClaudeLocalUsage {
    pub tokens_5h: u64,
    pub msgs_5h: u32,
    pub tokens_today: u64,
    pub msgs_today: u32,
}

pub fn accumulate_claude_jsonl(
    content: &str,
    now_utc: DateTime<Utc>,
    today_local: NaiveDate,
    seen_ids: &mut HashSet<String>,
    acc: &mut ClaudeLocalUsage,
) {
    let cut_5h = now_utc - ChronoDur::hours(5);
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.contains("\"usage\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if v.get("type").and_then(|x| x.as_str()) != Some("assistant") {
            continue;
        }
        let Some(msg) = v.get("message") else {
            continue;
        };
        let model = msg.get("model").and_then(|x| x.as_str()).unwrap_or("");
        if model == "<synthetic>" {
            continue;
        }
        let Some(usage) = msg.get("usage") else {
            continue;
        };
        let dedup_id = msg
            .get("id")
            .and_then(|x| x.as_str())
            .or_else(|| v.get("requestId").and_then(|x| x.as_str()))
            .or_else(|| v.get("uuid").and_then(|x| x.as_str()));
        if let Some(id) = dedup_id {
            if !seen_ids.insert(id.to_string()) {
                continue;
            }
        }

        let Some(ts_raw) = v.get("timestamp").and_then(|x| x.as_str()) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(ts_raw) else {
            continue;
        };
        let dt_utc = dt.with_timezone(&Utc);
        let dt_local_date = dt.with_timezone(&Local).date_naive();

        let inp = usage.get("input_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
        let out = usage.get("output_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
        let c_create = usage
            .get("cache_creation_input_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let c_read = usage
            .get("cache_read_input_tokens")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        let msg_tokens = inp.saturating_add(out).saturating_add(c_create).saturating_add(c_read);

        if dt_utc >= cut_5h {
            acc.tokens_5h = acc.tokens_5h.saturating_add(msg_tokens);
            acc.msgs_5h += 1;
        }
        if dt_local_date == today_local {
            acc.tokens_today = acc.tokens_today.saturating_add(msg_tokens);
            acc.msgs_today += 1;
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct GeminiLocalUsage {
    pub reqs_today: u32,
    pub tokens_today: u64,
    pub reqs_week: u32,
    pub tokens_week: u64,
    pub agy_reqs_today: u32,
    pub agy_reqs_week: u32,
    pub has_agy: bool,
}

/// Parses epoch-millisecond `history.jsonl` files written by Antigravity CLI (`agy`) or Claude Code.
/// Returns `(today_count, week_count)` in local calendar time.
pub fn parse_epoch_ms_history_jsonl(
    content: &str,
    now_utc: DateTime<Utc>,
    today_local: NaiveDate,
) -> (u32, u32) {
    let cut_7d = now_utc - ChronoDur::days(7);
    let mut today_cnt = 0u32;
    let mut week_cnt = 0u32;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(raw_ts) = v
            .get("timestamp")
            .or_else(|| v.get("ts"))
            .and_then(|x| x.as_i64())
        else {
            continue;
        };
        let dt_opt = if raw_ts >= 1_000_000_000_000 {
            Utc.timestamp_millis_opt(raw_ts).single()
        } else if raw_ts > 0 {
            Utc.timestamp_opt(raw_ts, 0).single()
        } else {
            None
        };
        let Some(dt_utc) = dt_opt else {
            continue;
        };
        if dt_utc >= cut_7d {
            week_cnt += 1;
        }
        if dt_utc.with_timezone(&Local).date_naive() == today_local {
            today_cnt += 1;
        }
    }
    (today_cnt, week_cnt)
}

fn gemini_entry_tokens(v: &Value) -> u64 {
    let Some(t) = v.get("tokens") else {
        return 0;
    };
    if let Some(tot) = t.get("total").and_then(|x| x.as_u64()) {
        return tot;
    }
    let inp = t.get("input").and_then(|x| x.as_u64()).unwrap_or(0);
    let out = t.get("output").and_then(|x| x.as_u64()).unwrap_or(0);
    let thoughts = t.get("thoughts").and_then(|x| x.as_u64()).unwrap_or(0);
    inp.saturating_add(out).saturating_add(thoughts)
}

pub fn collect_gemini_entries_from_str(
    content: &str,
    by_id: &mut HashMap<String, (DateTime<Utc>, u64)>,
    anon: &mut Vec<(DateTime<Utc>, u64)>,
) {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.starts_with('{') && trimmed.contains("\"messages\"") {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            if let Some(arr) = v.get("messages").and_then(|x| x.as_array()) {
                for m in arr {
                    if m.get("type").and_then(|x| x.as_str()) != Some("gemini") {
                        continue;
                    }
                    let Some(ts_raw) = m.get("timestamp").and_then(|x| x.as_str()) else {
                        continue;
                    };
                    let Ok(dt) = DateTime::parse_from_rfc3339(ts_raw) else {
                        continue;
                    };
                    let toks = gemini_entry_tokens(m);
                    let dt_utc = dt.with_timezone(&Utc);
                    if let Some(id) = m.get("id").and_then(|x| x.as_str()) {
                        by_id.insert(id.to_string(), (dt_utc, toks));
                    } else {
                        anon.push((dt_utc, toks));
                    }
                }
                return;
            }
        }
    }

    for line in trimmed.lines() {
        let l = line.trim();
        if l.is_empty() || !l.contains("\"gemini\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(l) else {
            continue;
        };
        if v.get("type").and_then(|x| x.as_str()) != Some("gemini") {
            continue;
        }
        let Some(ts_raw) = v.get("timestamp").and_then(|x| x.as_str()) else {
            continue;
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(ts_raw) else {
            continue;
        };
        let toks = gemini_entry_tokens(&v);
        let dt_utc = dt.with_timezone(&Utc);
        if let Some(id) = v.get("id").and_then(|x| x.as_str()) {
            by_id.insert(id.to_string(), (dt_utc, toks));
        } else {
            anon.push((dt_utc, toks));
        }
    }
}

pub fn summarize_gemini_entries(
    by_id: &HashMap<String, (DateTime<Utc>, u64)>,
    anon: &[(DateTime<Utc>, u64)],
    now_utc: DateTime<Utc>,
    today_local: NaiveDate,
) -> GeminiLocalUsage {
    let mut out = GeminiLocalUsage::default();
    let cut_7d = now_utc - ChronoDur::days(7);
    for (dt_utc, toks) in by_id.values().chain(anon.iter()) {
        if *dt_utc >= cut_7d {
            out.reqs_week += 1;
            out.tokens_week = out.tokens_week.saturating_add(*toks);
        }
        if dt_utc.with_timezone(&Local).date_naive() == today_local {
            out.reqs_today += 1;
            out.tokens_today = out.tokens_today.saturating_add(*toks);
        }
    }
    out
}

async fn try_fetch_claude_oauth_quota(home: Option<&Path>) -> Option<OAuthCacheEntry> {
    let now_s = now_unix_secs();
    if let Ok(g) = oauth_cache().lock() {
        if let Some(cached) = g.as_ref() {
            if now_s.saturating_sub(cached.fetched_at_secs) < OAUTH_CACHE_TTL_SECS {
                return Some(cached.clone());
            }
        }
    }

    let h = home?;
    let creds_path = h.join(".claude").join(".credentials.json");
    if !creds_path.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(creds_path).ok()?;
    let json = serde_json::from_str::<Value>(&raw).ok()?;
    let oauth = json.get("claudeAiOauth")?;
    let token = oauth.get("accessToken").and_then(|x| x.as_str())?.trim();
    if token.is_empty() {
        return None;
    }
    let expires_at_ms = oauth.get("expiresAt").and_then(|x| x.as_u64()).unwrap_or(0);
    if expires_at_ms > 0 && expires_at_ms <= now_s.saturating_mul(1000) {
        return None;
    }

    let cl = reqwest::Client::builder()
        .user_agent("SelaBar/0.3.1")
        .timeout(Duration::from_secs(6))
        .build()
        .ok()?;
    let resp = cl
        .get("https://api.anthropic.com/api/oauth/usage")
        .header("Authorization", format!("Bearer {}", token))
        .header("anthropic-beta", "oauth-2025-04-20")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Value = resp.json().await.ok()?;
    let (win_key, win_label) = if body
        .get("five_hour")
        .and_then(|w| w.get("utilization"))
        .is_some()
    {
        ("five_hour", "5 jam")
    } else if body
        .get("seven_day")
        .and_then(|w| w.get("utilization"))
        .is_some()
    {
        ("seven_day", "Mingguan")
    } else {
        return None;
    };
    let w = body.get(win_key)?;
    let used_pct = w.get("utilization")?.as_f64()? as f32;
    let resets_at_secs = w
        .get("resets_at")
        .and_then(|x| x.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.timestamp().max(0) as u64);

    let entry = OAuthCacheEntry {
        fetched_at_secs: now_s,
        used_pct: used_pct.clamp(0.0, 100.0),
        resets_at_secs,
        window_label: win_label.to_string(),
    };
    if let Ok(mut g) = oauth_cache().lock() {
        *g = Some(entry.clone());
    }
    Some(entry)
}

fn collect_claude_local(home: Option<&Path>) -> (bool, ClaudeLocalUsage) {
    let has_bin = binary_on_path(&["claude.exe", "claude.cmd", "claude"])
        || extra_cli_exists(home, &[r".local\bin\claude.exe", "claude.cmd"]);
    let has_dir = home
        .map(|h| h.join(".claude").is_dir() || h.join(".claude.json").is_file())
        .unwrap_or(false);
    let installed = has_bin || has_dir;
    if !installed {
        return (false, ClaudeLocalUsage::default());
    }

    let mut acc = ClaudeLocalUsage::default();
    let now_utc = Utc::now();
    let today = Local::now().date_naive();
    if let Some(projects_dir) = home.map(|h| h.join(".claude").join("projects")) {
        let files = collect_recent_files(
            &projects_dir,
            &[".jsonl"],
            Some(7 * 24 * 3600),
            MAX_FILES_PER_PROVIDER,
        );
        let mut seen = HashSet::new();
        for f in files {
            if let Some(txt) = read_tail_text(&f) {
                accumulate_claude_jsonl(&txt, now_utc, today, &mut seen, &mut acc);
            }
        }
    }
    if acc.msgs_today == 0 {
        if let Some(hist_path) = home.map(|h| h.join(".claude").join("history.jsonl")) {
            if hist_path.is_file() {
                if let Some(txt) = read_tail_text(&hist_path) {
                    let (hist_today, _) = parse_epoch_ms_history_jsonl(&txt, now_utc, today);
                    acc.msgs_today = hist_today;
                }
            }
        }
    }
    (true, acc)
}

fn collect_codex_local(home: Option<&Path>) -> (bool, Option<CodexRateSnapshot>) {
    let has_bin = binary_on_path(&["codex.exe", "codex.cmd", "codex"])
        || extra_cli_exists(home, &[r".local\bin\codex.exe", "codex.cmd"]);
    let has_dir = home
        .map(|h| {
            let c = h.join(".codex");
            c.join("auth.json").is_file()
                || c.join("config.toml").is_file()
                || c.join("sessions").is_dir()
        })
        .unwrap_or(false);
    let installed = has_bin || has_dir;
    if !installed {
        return (false, None);
    }

    if let Some(sessions_dir) = home.map(|h| h.join(".codex").join("sessions")) {
        let files = collect_recent_files(&sessions_dir, &[".jsonl"], None, 12);
        for f in files {
            if let Some(txt) = read_tail_text(&f) {
                if let Some(snap) = parse_codex_session_jsonl(&txt) {
                    return (true, Some(snap));
                }
            }
        }
    }
    (true, None)
}

fn collect_gemini_local(home: Option<&Path>) -> (bool, GeminiLocalUsage) {
    let has_gemini = binary_on_path(&["gemini.exe", "gemini.cmd", "gemini.ps1", "gemini"])
        || extra_cli_exists(home, &["gemini.cmd", "gemini.ps1"])
        || home
            .map(|h| {
                let g = h.join(".gemini");
                g.join("settings.json").is_file() || g.join("tmp").is_dir()
            })
            .unwrap_or(false);
    let has_agy = binary_on_path(&["agy.exe", "agy.cmd", "agy"])
        || extra_cli_exists(home, &[r".local\bin\agy.exe", "agy.cmd"])
        || home
            .map(|h| h.join(".gemini").join("antigravity-cli").is_dir())
            .unwrap_or(false);
    let installed = has_gemini || has_agy;
    if !installed {
        return (false, GeminiLocalUsage::default());
    }

    let now_utc = Utc::now();
    let today = Local::now().date_naive();
    let mut by_id = HashMap::new();
    let mut anon = Vec::new();
    if let Some(tmp_dir) = home.map(|h| h.join(".gemini").join("tmp")) {
        let files = collect_recent_files(
            &tmp_dir,
            &[".jsonl", ".json"],
            Some(7 * 24 * 3600),
            MAX_FILES_PER_PROVIDER,
        );
        for f in files {
            let fname = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !fname.starts_with("session-") {
                continue;
            }
            if let Some(txt) = read_tail_text(&f) {
                collect_gemini_entries_from_str(&txt, &mut by_id, &mut anon);
            }
        }
    }
    let mut summary = summarize_gemini_entries(&by_id, &anon, now_utc, today);
    summary.has_agy = has_agy;

    if let Some(agy_hist) = home.map(|h| {
        h.join(".gemini")
            .join("antigravity-cli")
            .join("history.jsonl")
    }) {
        if agy_hist.is_file() {
            if let Some(txt) = read_tail_text(&agy_hist) {
                let (agy_today, agy_week) = parse_epoch_ms_history_jsonl(&txt, now_utc, today);
                summary.agy_reqs_today = agy_today;
                summary.agy_reqs_week = agy_week;
                summary.reqs_today = summary.reqs_today.saturating_add(agy_today);
                summary.reqs_week = summary.reqs_week.saturating_add(agy_week);
            }
        }
    }
    (true, summary)
}

pub fn parse_agy_usage_json(raw: &str, now_secs: i64) -> Option<Vec<AiLimitItem>> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let groups = v
        .get("command")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.get("groups"))
        .and_then(|g| g.as_array())?;

    let gemini_group = groups
        .iter()
        .find(|g| {
            g.get("name")
                .and_then(|x| x.as_str())
                .map(|n| n.eq_ignore_ascii_case("Gemini Models") || n.to_lowercase().contains("gemini"))
                .unwrap_or(false)
        })
        .or_else(|| groups.first())?;

    let buckets = gemini_group.get("buckets").and_then(|b| b.as_array())?;
    let third_party_note = groups
        .iter()
        .find(|g| {
            g.get("name")
                .and_then(|x| x.as_str())
                .map(|n| n.to_lowercase().contains("claude"))
                .unwrap_or(false)
        })
        .and_then(|g| g.get("buckets").and_then(|b| b.as_array()))
        .map(|arr| {
            let mut p5 = None;
            let mut pw = None;
            for b in arr {
                let win = b.get("window").and_then(|x| x.as_str()).unwrap_or("");
                let rem = b
                    .get("remaining_fraction")
                    .and_then(|x| x.as_f64())
                    .map(|f| (f * 100.0).clamp(0.0, 100.0).round() as i32);
                if win == "5h" {
                    p5 = rem;
                } else if win == "weekly" {
                    pw = rem;
                }
            }
            match (p5, pw) {
                (Some(a), Some(b)) => format!(" · Claude/GPT 5j: {}% · 7h: {}%", a, b),
                _ => String::new(),
            }
        })
        .unwrap_or_default();

    let mut out = Vec::new();
    for (want_win, item_id, label, win_label, title_label) in [
        ("5h", "agy_5h", "AGY 5h", "5 hours", "Antigravity 5h"),
        ("weekly", "agy_weekly", "AGY 7d", "Weekly", "Antigravity Weekly"),
    ] {
        let Some(b) = buckets.iter().find(|b| {
            b.get("window").and_then(|x| x.as_str()) == Some(want_win)
                || b.get("id")
                    .and_then(|x| x.as_str())
                    .map(|s| s.ends_with(want_win))
                    .unwrap_or(false)
        }) else {
            continue;
        };

        let rem_frac = b
            .get("remaining_fraction")
            .and_then(|x| x.as_f64())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0) as f32;
        let rem_pct = (rem_frac * 100.0).clamp(0.0, 100.0);
        let used_pct = (100.0 - rem_pct).clamp(0.0, 100.0);

        let reset_ts = b
            .get("reset_time")
            .and_then(|x| x.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.timestamp())
            .unwrap_or(0);
        let reset_label = if reset_ts > now_secs {
            format_reset_countdown(reset_ts - now_secs)
        } else if rem_pct >= 99.5 {
            "Full".to_string()
        } else {
            win_label.to_string()
        };

        let detail = format!(
            "{}: {:.0}% left · {}{}",
            title_label, rem_pct, reset_label, third_party_note
        );
        out.push(AiLimitItem {
            id: item_id.to_string(),
            provider: item_id.to_string(),
            label: label.to_string(),
            window: win_label.to_string(),
            used_pct,
            ring_fill: rem_frac,
            center_text: format!("{:.0}%", rem_pct),
            reset_label,
            detail,
            installed: true,
        });
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

async fn try_fetch_agy_usage(force_refresh: bool) -> Option<Vec<AiLimitItem>> {
    let now_s = now_unix_secs();
    if !force_refresh {
        if let Ok(g) = agy_cache().lock() {
            if let Some((ts, items)) = g.as_ref() {
                if now_s.saturating_sub(*ts) < AGY_CACHE_TTL_SECS && !items.is_empty() {
                    return Some(items.clone());
                }
            }
        }
    }

    let agy_bin = find_binary_path(&["agy.exe", "agy.cmd", "agy"], Some(r"agy\bin\agy.exe"))?;
    let mut cmd = tokio::process::Command::new(&agy_bin);
    cmd.args(["usage", "--json"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);

    let output = tokio::time::timeout(Duration::from_secs(10), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed = parse_agy_usage_json(&stdout, now_s as i64)?;
    if let Ok(mut g) = agy_cache().lock() {
        *g = Some((now_s, parsed.clone()));
    }
    Some(parsed)
}

pub async fn collect_ai_usage() -> Vec<AiLimitItem> {
    collect_ai_usage_with_options(false).await
}

pub async fn collect_ai_usage_fresh() -> Vec<AiLimitItem> {
    collect_ai_usage_with_options(true).await
}

pub async fn collect_ai_usage_with_options(force_refresh: bool) -> Vec<AiLimitItem> {
    let home = user_home();
    let home_clone = home.clone();

    let local_fut = tokio::task::spawn_blocking(move || {
        let h = home_clone.as_deref();
        (
            collect_claude_local(h),
            collect_codex_local(h),
            collect_gemini_local(h),
        )
    });
    let agy_fut = try_fetch_agy_usage(force_refresh);
    let (local_res, agy_items_opt) = tokio::join!(local_fut, agy_fut);
    let (claude_res, codex_res, gemini_res) = local_res.unwrap_or_default();

    // Claude Code
    let (claude_installed, claude_local) = claude_res;
    let claude_item = if !claude_installed {
        AiLimitItem {
            id: "claude".to_string(),
            provider: "claude".to_string(),
            label: "Claude".to_string(),
            window: "5 hours".to_string(),
            used_pct: 0.0,
            ring_fill: 0.0,
            center_text: "-".to_string(),
            reset_label: "Not installed".to_string(),
            detail: "Claude Code not detected on this device".to_string(),
            installed: false,
        }
    } else if let Some(oauth) = try_fetch_claude_oauth_quota(home.as_deref()).await {
        let now_s = now_unix_secs() as i64;
        let reset = oauth
            .resets_at_secs
            .map(|r| format_reset_countdown(r as i64 - now_s))
            .unwrap_or_else(|| oauth.window_label.clone());
        let rem_pct = (100.0 - oauth.used_pct).clamp(0.0, 100.0);
        let detail = if claude_local.tokens_today > 0 {
            format!(
                "{:.0}% left ({:.0}% used · {}) · Today {} tok ({} msg)",
                rem_pct,
                oauth.used_pct,
                oauth.window_label,
                fmt_compact_tokens(claude_local.tokens_today),
                claude_local.msgs_today
            )
        } else {
            format!(
                "{:.0}% left ({}) · {}",
                rem_pct, oauth.window_label, reset
            )
        };
        AiLimitItem {
            id: "claude".to_string(),
            provider: "claude".to_string(),
            label: "Claude".to_string(),
            window: oauth.window_label,
            used_pct: oauth.used_pct,
            ring_fill: (rem_pct / 100.0).clamp(0.0, 1.0),
            center_text: format!("{:.0}%", rem_pct),
            reset_label: reset,
            detail,
            installed: true,
        }
    } else if claude_local.tokens_5h > 0 {
        let pct = (claude_local.tokens_5h as f32 / CLAUDE_5H_REF_TOKENS * 100.0).clamp(4.0, 100.0);
        let tok_s = fmt_compact_tokens(claude_local.tokens_5h);
        AiLimitItem {
            id: "claude".to_string(),
            provider: "claude".to_string(),
            label: "Claude".to_string(),
            window: "5 hours".to_string(),
            used_pct: pct,
            ring_fill: (1.0 - pct / 100.0).clamp(0.15, 0.95),
            center_text: tok_s.clone(),
            reset_label: format!("5h · {} msg", claude_local.msgs_5h),
            detail: format!(
                "Detected · 5h: {} tok ({} msg) · Today: {} tok",
                tok_s,
                claude_local.msgs_5h,
                fmt_compact_tokens(claude_local.tokens_today)
            ),
            installed: true,
        }
    } else if claude_local.tokens_today > 0 || claude_local.msgs_today > 0 {
        let center_text = if claude_local.tokens_today > 0 {
            fmt_compact_tokens(claude_local.tokens_today)
        } else {
            format!("{}p", claude_local.msgs_today)
        };
        let detail = if claude_local.tokens_today > 0 {
            format!(
                "Detected · Today: {} tok ({} msg)",
                fmt_compact_tokens(claude_local.tokens_today),
                claude_local.msgs_today
            )
        } else {
            format!(
                "Detected · Today: {} prompts in Claude Code",
                claude_local.msgs_today
            )
        };
        AiLimitItem {
            id: "claude".to_string(),
            provider: "claude".to_string(),
            label: "Claude".to_string(),
            window: "Today".to_string(),
            used_pct: 4.0,
            ring_fill: 0.90,
            center_text,
            reset_label: format!("{} msg", claude_local.msgs_today),
            detail,
            installed: true,
        }
    } else {
        AiLimitItem {
            id: "claude".to_string(),
            provider: "claude".to_string(),
            label: "Claude".to_string(),
            window: "Local".to_string(),
            used_pct: 0.0,
            ring_fill: 0.0,
            center_text: "Ready".to_string(),
            reset_label: "Detected".to_string(),
            detail: "Claude Code detected · No active session in the last 5h".to_string(),
            installed: true,
        }
    };

    // OpenAI Codex CLI
    let (codex_installed, codex_snap) = codex_res;
    let codex_item = if !codex_installed {
        AiLimitItem {
            id: "codex".to_string(),
            provider: "codex".to_string(),
            label: "Codex".to_string(),
            window: "Quota".to_string(),
            used_pct: 0.0,
            ring_fill: 0.0,
            center_text: "-".to_string(),
            reset_label: "Not installed".to_string(),
            detail: "OpenAI Codex CLI not detected on this device".to_string(),
            installed: false,
        }
    } else if let Some(snap) = codex_snap {
        let now_s = now_unix_secs() as i64;
        let win = format_window_minutes(snap.window_minutes);
        if snap.resets_at > now_s {
            let used_pct = (snap.used_percent as f32).clamp(0.0, 100.0);
            let rem_pct = (100.0 - used_pct).clamp(0.0, 100.0);
            let reset = format_reset_countdown(snap.resets_at - now_s);
            let mut detail = if snap.total_tokens > 0 {
                format!(
                    "{:.0}% left ({:.0}% used · {} tok this session) · {} ({})",
                    rem_pct,
                    used_pct,
                    fmt_compact_tokens(snap.total_tokens),
                    reset,
                    win
                )
            } else {
                format!(
                    "{:.0}% left ({:.0}% used · {}) · {}",
                    rem_pct, used_pct, win, reset
                )
            };
            if !snap.plan_type.is_empty() {
                detail.push_str(&format!(" · {}", snap.plan_type));
            }
            AiLimitItem {
                id: "codex".to_string(),
                provider: "codex".to_string(),
                label: "Codex".to_string(),
                window: win,
                used_pct,
                ring_fill: (rem_pct / 100.0).clamp(0.0, 1.0),
                center_text: format!("{:.0}%", rem_pct),
                reset_label: reset,
                detail,
                installed: true,
            }
        } else {
            AiLimitItem {
                id: "codex".to_string(),
                provider: "codex".to_string(),
                label: "Codex".to_string(),
                window: win,
                used_pct: 0.0,
                ring_fill: 1.0,
                center_text: "100%".to_string(),
                reset_label: "Reset".to_string(),
                detail: format!(
                    "Detected · 100% left (quota reset; last session {:.0}% used)",
                    snap.used_percent
                ),
                installed: true,
            }
        }
    } else {
        AiLimitItem {
            id: "codex".to_string(),
            provider: "codex".to_string(),
            label: "Codex".to_string(),
            window: "Local".to_string(),
            used_pct: 0.0,
            ring_fill: 0.0,
            center_text: "Ready".to_string(),
            reset_label: "Detected".to_string(),
            detail: "OpenAI Codex CLI detected · No rate-limit data yet".to_string(),
            installed: true,
        }
    };

    // Gemini CLI + Antigravity CLI (agy)
    let (gemini_installed, gemini_local) = gemini_res;
    let source_name = if gemini_local.has_agy && gemini_local.agy_reqs_today > 0 {
        "Antigravity / Gemini"
    } else if gemini_local.has_agy {
        "Gemini & Antigravity CLI"
    } else {
        "Gemini CLI"
    };
    let gemini_item = if !gemini_installed {
        AiLimitItem {
            id: "gemini".to_string(),
            provider: "gemini".to_string(),
            label: "Gemini".to_string(),
            window: "Daily".to_string(),
            used_pct: 0.0,
            ring_fill: 0.0,
            center_text: "-".to_string(),
            reset_label: "Not installed".to_string(),
            detail: "Gemini CLI not detected on this device".to_string(),
            installed: false,
        }
    } else if gemini_local.reqs_today > 0 {
        let used_pct =
            (gemini_local.reqs_today as f32 / GEMINI_DAILY_REQ_LIMIT * 100.0).clamp(0.0, 100.0);
        let rem_pct = (100.0 - used_pct).clamp(0.0, 100.0);
        let center_text = if used_pct >= 1.0 {
            format!("{:.0}%", rem_pct)
        } else {
            format!("{}r", gemini_local.reqs_today)
        };
        let detail = if gemini_local.tokens_today > 0 {
            format!(
                "{} detected · Today: {} req ({} tok) · 7d: {} tok",
                source_name,
                gemini_local.reqs_today,
                fmt_compact_tokens(gemini_local.tokens_today),
                fmt_compact_tokens(gemini_local.tokens_week)
            )
        } else {
            format!(
                "{} detected · Today: {} prompts ({} in 7 days)",
                source_name, gemini_local.reqs_today, gemini_local.reqs_week
            )
        };
        AiLimitItem {
            id: "gemini".to_string(),
            provider: "gemini".to_string(),
            label: "Gemini".to_string(),
            window: "Daily".to_string(),
            used_pct,
            ring_fill: (rem_pct / 100.0).clamp(0.05, 1.0),
            center_text,
            reset_label: format!("{}/1k day", gemini_local.reqs_today),
            detail,
            installed: true,
        }
    } else {
        let reset_label = if gemini_local.tokens_week > 0 {
            format!("7h: {}", fmt_compact_tokens(gemini_local.tokens_week))
        } else if gemini_local.reqs_week > 0 {
            format!("7h: {}r", gemini_local.reqs_week)
        } else {
            "0/1k hr".to_string()
        };
        let detail = if gemini_local.tokens_week > 0 {
            format!(
                "{} terdeteksi · Hari ini 0 req · 7 hari: {} req ({} tok)",
                source_name,
                gemini_local.reqs_week,
                fmt_compact_tokens(gemini_local.tokens_week)
            )
        } else if gemini_local.reqs_week > 0 {
            format!(
                "{} terdeteksi · Hari ini 0 req · 7 hari: {} prompt",
                source_name, gemini_local.reqs_week
            )
        } else {
            format!("{} terdeteksi · Hari ini belum ada request", source_name)
        };
        AiLimitItem {
            id: "gemini".to_string(),
            provider: "gemini".to_string(),
            label: "Gemini".to_string(),
            window: "Harian".to_string(),
            used_pct: 0.0,
            ring_fill: 0.0,
            center_text: "Siap".to_string(),
            reset_label,
            detail,
            installed: true,
        }
    };

    if let Some(agy_items) = agy_items_opt {
        let mut items = vec![claude_item, codex_item];
        items.extend(agy_items);
        items
    } else {
        vec![claude_item, codex_item, gemini_item]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_codex_token_count_rate_limits() {
        let sample = r#"{"timestamp":"2026-10-19T08:06:57Z","payload":{"type":"session_meta"}}
{"timestamp":"2026-10-19T08:15:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":12400}},"rate_limits":{"plan_type":"plus","primary":{"used_percent":79.0,"window_minutes":43200,"resets_at":1794883579}}}}
{"timestamp":"2026-10-19T08:20:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":15800}},"rate_limits":{"plan_type":"plus","primary":{"used_percent":80.0,"window_minutes":300,"resets_at":1794883999}}}}"#;
        let snap = parse_codex_session_jsonl(sample).expect("must parse codex rate_limits");
        assert_eq!(snap.used_percent, 80.0);
        assert_eq!(snap.window_minutes, 300);
        assert_eq!(snap.resets_at, 1794883999);
        assert_eq!(snap.total_tokens, 15800);
        assert_eq!(snap.plan_type, "plus");
    }

    #[test]
    fn parses_claude_jsonl_dedup_and_skips_synthetic() {
        let now_utc = Utc.with_ymd_and_hms(2026, 9, 2, 12, 0, 0).unwrap();
        let today = now_utc.with_timezone(&Local).date_naive();
        let ts_recent = (now_utc - ChronoDur::hours(1)).to_rfc3339();
        let ts_today_old = (now_utc - ChronoDur::hours(7)).to_rfc3339();

        let sample = format!(
            "{}\n{}\n{}\n{}\n",
            serde_json::json!({"type":"assistant","timestamp":ts_recent,"message":{"id":"m1","model":"claude-sonnet-4","usage":{"input_tokens":1000,"output_tokens":500,"cache_creation_input_tokens":200,"cache_read_input_tokens":300}}}),
            serde_json::json!({"type":"assistant","timestamp":ts_recent,"message":{"id":"m1","model":"claude-sonnet-4","usage":{"input_tokens":1000,"output_tokens":500,"cache_creation_input_tokens":200,"cache_read_input_tokens":300}}}),
            serde_json::json!({"type":"assistant","timestamp":ts_recent,"message":{"id":"m_syn","model":"<synthetic>","usage":{"input_tokens":9999,"output_tokens":9999}}}),
            serde_json::json!({"type":"assistant","timestamp":ts_today_old,"message":{"id":"m2","model":"claude-sonnet-4","usage":{"input_tokens":400,"output_tokens":100}}})
        );
        let mut seen = HashSet::new();
        let mut acc = ClaudeLocalUsage::default();
        accumulate_claude_jsonl(&sample, now_utc, today, &mut seen, &mut acc);
        assert_eq!(acc.msgs_5h, 1);
        assert_eq!(acc.tokens_5h, 2000);
        assert!(acc.tokens_today >= 2000);
    }

    #[test]
    fn parses_gemini_jsonl_dedup_by_message_id() {
        let now_utc = Utc.with_ymd_and_hms(2026, 8, 26, 10, 0, 0).unwrap();
        let today = now_utc.with_timezone(&Local).date_naive();
        let ts = (now_utc - ChronoDur::minutes(30)).to_rfc3339();
        let sample = format!(
            "{}\n{}\n{}\n",
            r#"{"sessionId":"s1","startTime":"2026-08-26T09:00:00Z"}"#,
            serde_json::json!({"id":"g1","timestamp":ts,"type":"gemini","tokens":{"input":9000,"output":40,"total":9040}}),
            serde_json::json!({"id":"g1","timestamp":ts,"type":"gemini","tokens":{"input":9000,"output":46,"total":9046},"toolCalls":[]})
        );
        let mut by_id = HashMap::new();
        let mut anon = Vec::new();
        collect_gemini_entries_from_str(&sample, &mut by_id, &mut anon);
        let summary = summarize_gemini_entries(&by_id, &anon, now_utc, today);
        assert_eq!(summary.reqs_today, 1);
        assert_eq!(summary.tokens_today, 9046);
        assert_eq!(summary.reqs_week, 1);
    }

    #[test]
    fn parses_agy_epoch_ms_history_jsonl() {
        let now_utc = Utc.with_ymd_and_hms(2026, 12, 4, 10, 45, 0).unwrap();
        let today = now_utc.with_timezone(&Local).date_naive();
        let ms_today = (now_utc - ChronoDur::minutes(4)).timestamp_millis();
        let ms_3d_ago = (now_utc - ChronoDur::days(3)).timestamp_millis();
        let ms_old = (now_utc - ChronoDur::days(12)).timestamp_millis();

        let sample = format!(
            "{}\n{}\n{}\n",
            serde_json::json!({"display":"halo","timestamp":ms_today,"workspace":"C:\\Users\\Asus"}),
            serde_json::json!({"display":"cek repo","timestamp":ms_3d_ago,"workspace":"D:\\work"}),
            serde_json::json!({"display":"lama","timestamp":ms_old,"workspace":"D:\\old"})
        );
        let (today_cnt, week_cnt) = parse_epoch_ms_history_jsonl(&sample, now_utc, today);
        assert_eq!(today_cnt, 1);
        assert_eq!(week_cnt, 2);
    }

    #[test]
    fn parses_agy_usage_json_5h_and_weekly() {
        let now_utc = Utc.with_ymd_and_hms(2026, 12, 4, 11, 0, 0).unwrap();
        let reset_5h = (now_utc + ChronoDur::hours(4) + ChronoDur::minutes(4)).to_rfc3339();
        let reset_wk = (now_utc + ChronoDur::days(6) + ChronoDur::hours(23)).to_rfc3339();
        let sample = serde_json::json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {
                                    "id": "gemini-weekly",
                                    "name": "Weekly Limit Remaining",
                                    "window": "weekly",
                                    "remaining_fraction": 0.89616,
                                    "reset_time": reset_wk
                                },
                                {
                                    "id": "gemini-5h",
                                    "name": "Five Hour Limit Remaining",
                                    "window": "5h",
                                    "remaining_fraction": 0.63565,
                                    "reset_time": reset_5h
                                }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"},
                                {"id": "3p-5h", "window": "5h", "remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"}
                            ]
                        }
                    ]
                }
            }
        })
        .to_string();

        let items = parse_agy_usage_json(&sample, now_utc.timestamp()).expect("must parse agy usage json");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "agy_5h");
        assert_eq!(items[0].label, "AGY 5h");
        assert_eq!(items[0].center_text, "64%");
        assert_eq!(items[0].reset_label, "Resets in 4h 4m");
        assert!((items[0].ring_fill - 0.63565).abs() < 0.001);
        assert!(items[0].used_pct > 36.0 && items[0].used_pct < 37.0);

        assert_eq!(items[1].id, "agy_weekly");
        assert_eq!(items[1].label, "AGY 7d");
        assert_eq!(items[1].center_text, "90%");
        assert_eq!(items[1].reset_label, "Resets in 6d 23h");
        assert!((items[1].ring_fill - 0.89616).abs() < 0.001);
    }

    #[test]
    fn formats_windows_and_resets_cleanly() {
        assert_eq!(format_window_minutes(300), "5 hours");
        assert_eq!(format_window_minutes(43200), "4 weeks");
        assert_eq!(format_reset_countdown(0), "Reset");
        assert_eq!(format_reset_countdown(7500), "Resets in 2h 5m");
    }
}
