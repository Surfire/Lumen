//! Single-source-of-truth redacted diagnostic report builder & bounded ring buffer.
//!
//! Zero UI dependencies, zero disk I/O, zero hot-path overhead:
//! - Callers record only low-frequency lifecycle/error events into `DiagnosticRingBuffer`.
//! - Every string field, stderr tail, panic excerpt, and event message passes through
//!   `redact_diagnostic_text` before rendering a plain-text report for issue filing.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt::Write as _;

/// Maximum number of lifecycle/error events retained in memory.
pub const MAX_RING_EVENTS: usize = 200;
/// Maximum UTF-8 byte length of a single event message.
pub const MAX_EVENT_MESSAGE_BYTES: usize = 512;
/// Maximum total UTF-8 byte budget for messages stored in a `DiagnosticRingBuffer`.
pub const MAX_RING_TOTAL_BYTES: usize = 64 * 1024;
/// Maximum UTF-8 byte length retained for `llama-server` stderr or panic log tails.
pub const MAX_EXCERPT_BYTES: usize = 4 * 1024;

/// One low-frequency lifecycle or error event retained in the in-memory ring buffer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticEvent {
    #[serde(default)]
    pub ts_unix: u64,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub component: String,
    #[serde(default)]
    pub message: String,
}

/// Fixed-capacity FIFO in-memory ring buffer for low-frequency diagnostic events.
#[derive(Clone, Debug, Default)]
pub struct DiagnosticRingBuffer {
    events: VecDeque<DiagnosticEvent>,
    total_message_bytes: usize,
}

impl DiagnosticRingBuffer {
    /// Creates an empty diagnostic ring buffer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a single lifecycle/error event, evicting oldest entries to stay within
    /// `MAX_RING_EVENTS` and `MAX_RING_TOTAL_BYTES`.
    pub fn push(
        &mut self,
        ts_unix: u64,
        level: impl Into<String>,
        component: impl Into<String>,
        message: impl AsRef<str>,
    ) {
        let clamped = truncate_utf8_prefix(message.as_ref().trim(), MAX_EVENT_MESSAGE_BYTES);
        let msg_bytes = clamped.len();
        while self.events.len() >= MAX_RING_EVENTS
            || (!self.events.is_empty()
                && self.total_message_bytes.saturating_add(msg_bytes) > MAX_RING_TOTAL_BYTES)
        {
            if let Some(evicted) = self.events.pop_front() {
                self.total_message_bytes = self
                    .total_message_bytes
                    .saturating_sub(evicted.message.len());
            }
        }
        self.total_message_bytes = self.total_message_bytes.saturating_add(msg_bytes);
        self.events.push_back(DiagnosticEvent {
            ts_unix,
            level: truncate_utf8_prefix(level.into().trim(), 16),
            component: truncate_utf8_prefix(component.into().trim(), 48),
            message: clamped,
        });
    }

    /// Returns a cloned chronological snapshot of all buffered events.
    pub fn snapshot(&self) -> Vec<DiagnosticEvent> {
        self.events.iter().cloned().collect()
    }

    /// Returns the number of currently buffered events.
    pub fn len(&self) -> usize {
        self.events.len()
    }

    /// Returns `true` when no events are currently buffered.
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// One labeled key-value section in a diagnostic report (e.g., Index, Gemma, Updater).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticSection {
    pub title: String,
    pub rows: Vec<DiagnosticRow>,
}

/// One key-value status row inside a `DiagnosticSection`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticRow {
    pub label: String,
    pub value: String,
}

impl DiagnosticRow {
    /// Creates a new diagnostic key-value row.
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
        }
    }
}

/// Platform-neutral input payload rendered into a redacted plain-text diagnostic report.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticsReport {
    pub generated_at: String,
    pub app_version: String,
    pub app_build: String,
    pub platform: String,
    pub arch: String,
    pub rosetta_translated: Option<bool>,
    pub os_version: String,
    pub cpu_model: String,
    pub cpu_cores: Option<u32>,
    pub cpu_features: Vec<String>,
    pub ram_mb: Option<u64>,
    pub memory_tier: String,
    pub gpu_summary: Option<String>,
    pub install_mode: Option<String>,
    /// Private user home directory path used ONLY to scrub occurrences; never printed verbatim.
    pub home_hint: Option<String>,
    pub sections: Vec<DiagnosticSection>,
    pub gemma_stderr_tail: Option<String>,
    pub panic_log_tail: Option<String>,
    pub events: Vec<DiagnosticEvent>,
}

/// Formats a Unix timestamp in seconds as UTC ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`).
pub fn format_utc_iso8601(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = unix_secs_to_utc_parts(unix_secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Formats the default redacted diagnostics filename (`Lumen-diagnostics-YYYYMMDD-HHMMSS.txt`).
pub fn default_diagnostics_filename(unix_secs: u64) -> String {
    let (year, month, day, hour, minute, second) = unix_secs_to_utc_parts(unix_secs);
    format!("Lumen-diagnostics-{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}.txt")
}

fn unix_secs_to_utc_parts(unix_secs: u64) -> (i64, i64, i64, u64, u64, u64) {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    // Howard Hinnant civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };
    (year, month, day, hour, minute, second)
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes at a valid char boundary,
/// appending `"..."` when truncated.
pub fn truncate_utf8_prefix(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes <= 3 {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_string();
    }
    let mut end = max_bytes - 3;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + 3);
    out.push_str(&text[..end]);
    out.push_str("...");
    out
}

/// Retains at most the trailing `max_bytes` UTF-8 bytes of `text` at a valid char boundary,
/// prefixing `"... "` when leading bytes were dropped.
pub fn truncate_utf8_tail(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes <= 4 {
        let mut start = text.len().saturating_sub(max_bytes);
        while start < text.len() && !text.is_char_boundary(start) {
            start += 1;
        }
        return text[start..].to_string();
    }
    let mut start = text.len().saturating_sub(max_bytes - 4);
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    let mut out = String::with_capacity(text.len() - start + 4);
    out.push_str("... ");
    out.push_str(&text[start..]);
    out
}

fn is_path_terminator(b: u8) -> bool {
    matches!(
        b,
        b'/' | b'\\'
            | b' '
            | b'\t'
            | b'\r'
            | b'\n'
            | b'"'
            | b'\''
            | b')'
            | b']'
            | b'}'
            | b','
            | b';'
            | b':'
    )
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
}

fn redact_home_hint(input: &str, home_hint: &str) -> String {
    let trimmed = home_hint.trim().trim_end_matches(['/', '\\']);
    if trimmed.len() < 3 {
        return input.to_string();
    }
    let mut out = input.replace(trimmed, "<HOME>");
    // Also handle slash-flipped Windows home hints (e.g. `C:/Users/Alice` vs `C:\Users\Alice`).
    if trimmed.contains('\\') {
        let fwd = trimmed.replace('\\', "/");
        out = out.replace(&fwd, "<HOME>");
    }
    // Case-insensitive pass for Windows drive paths (`c:\users\alice`).
    if trimmed.as_bytes().get(1) == Some(&b':') {
        let lower_hint = trimmed.to_ascii_lowercase();
        out = replace_ascii_case_insensitive(&out, &lower_hint, "<HOME>");
        let lower_fwd = lower_hint.replace('\\', "/");
        out = replace_ascii_case_insensitive(&out, &lower_fwd, "<HOME>");
    }
    out
}

fn replace_ascii_case_insensitive(haystack: &str, needle_lower: &str, replacement: &str) -> String {
    if needle_lower.is_empty() || haystack.len() < needle_lower.len() {
        return haystack.to_string();
    }
    let lower = haystack.to_ascii_lowercase();
    if !lower.contains(needle_lower) {
        return haystack.to_string();
    }
    let mut out = String::with_capacity(haystack.len());
    let mut cursor = 0usize;
    let nlen = needle_lower.len();
    while cursor < haystack.len() {
        if let Some(rel) = lower[cursor..].find(needle_lower) {
            let hit = cursor + rel;
            // Ensure byte offsets stay on valid UTF-8 boundaries in `haystack`.
            if haystack.is_char_boundary(hit) && haystack.is_char_boundary(hit + nlen) {
                out.push_str(&haystack[cursor..hit]);
                out.push_str(replacement);
                cursor = hit + nlen;
                continue;
            }
        }
        out.push_str(&haystack[cursor..]);
        break;
    }
    out
}

fn redact_posix_user_homes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let prefix = if bytes[i..].starts_with(b"/private/Users/") {
            Some("/private/Users/")
        } else if bytes[i..].starts_with(b"/Users/") {
            Some("/Users/")
        } else if bytes[i..].starts_with(b"/home/") {
            Some("/home/")
        } else {
            None
        };
        if let Some(p) = prefix {
            let user_start = i + p.len();
            let mut user_end = user_start;
            while user_end < bytes.len() && !is_path_terminator(bytes[user_end]) {
                user_end += 1;
            }
            if user_end > user_start {
                let user = &input[user_start..user_end];
                if !user.eq_ignore_ascii_case("Shared") {
                    out.push_str("<HOME>");
                    i = user_end;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_windows_user_homes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 9 <= bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
            && bytes[i + 3..i + 8].eq_ignore_ascii_case(b"users")
            && matches!(bytes[i + 8], b'\\' | b'/')
        {
            let user_start = i + 9;
            let mut user_end = user_start;
            while user_end < bytes.len() && !is_path_terminator(bytes[user_end]) {
                user_end += 1;
            }
            if user_end > user_start {
                let user = &input[user_start..user_end];
                if !user.eq_ignore_ascii_case("Public") && !user.eq_ignore_ascii_case("Default") {
                    out.push_str("<HOME>");
                    i = user_end;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_url_credentials(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some(rel) = input[i..].find("://") {
            let scheme_end = i + rel + 3;
            out.push_str(&input[i..scheme_end]);
            i = scheme_end;
            // Scan authority up to `/`, `?`, `#`, or whitespace.
            let mut auth_end = i;
            while auth_end < bytes.len()
                && !matches!(
                    bytes[auth_end],
                    b'/' | b'?' | b'#' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\''
                )
            {
                auth_end += 1;
            }
            if let Some(at_rel) = input[i..auth_end].rfind('@') {
                out.push_str("<REDACTED>@");
                out.push_str(&input[i + at_rel + 1..auth_end]);
            } else {
                out.push_str(&input[i..auth_end]);
            }
            i = auth_end;
        } else {
            out.push_str(&input[i..]);
            break;
        }
    }
    out
}

fn redact_bearer_and_kv_secrets(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        // 1. `Bearer <token>` (case-insensitive)
        if i + 7 <= bytes.len() && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ") {
            let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
            if prev_ok {
                let mut tok_start = i + 7;
                while tok_start < bytes.len() && bytes[tok_start] == b' ' {
                    tok_start += 1;
                }
                let mut tok_end = tok_start;
                while tok_end < bytes.len() && is_token_char(bytes[tok_end]) {
                    tok_end += 1;
                }
                if tok_end > tok_start {
                    out.push_str("Bearer <REDACTED>");
                    i = tok_end;
                    continue;
                }
            }
        }

        // 2. Key-value secret parameters (`api_key=...`, `token=...`, `password=...`, etc.)
        let kv_prefixes: &[&[u8]] = &[
            b"api_key=",
            b"api-key=",
            b"apikey=",
            b"x-api-key:",
            b"authorization:",
            b"access_token=",
            b"refresh_token=",
            b"token=",
            b"password=",
            b"passwd=",
            b"secret=",
        ];
        let mut matched_kv = None;
        if i == 0 || !bytes[i - 1].is_ascii_alphanumeric() {
            for &pat in kv_prefixes {
                if i + pat.len() <= bytes.len() && bytes[i..i + pat.len()].eq_ignore_ascii_case(pat)
                {
                    matched_kv = Some(pat.len());
                    break;
                }
            }
        }
        if let Some(plen) = matched_kv {
            let is_auth_header = bytes[i..i + plen].eq_ignore_ascii_case(b"authorization:");
            out.push_str(&input[i..i + plen]);
            let mut val_start = i + plen;
            while val_start < bytes.len() && bytes[val_start] == b' ' {
                out.push(' ');
                val_start += 1;
            }
            let mut val_end = val_start;
            while val_end < bytes.len()
                && !matches!(
                    bytes[val_end],
                    b'&' | b' '
                        | b'\t'
                        | b'\r'
                        | b'\n'
                        | b'"'
                        | b'\''
                        | b','
                        | b';'
                        | b')'
                        | b']'
                        | b'}'
                )
            {
                val_end += 1;
            }
            if is_auth_header && val_end > val_start {
                let first_word = &bytes[val_start..val_end];
                let is_scheme = first_word.eq_ignore_ascii_case(b"bearer")
                    || first_word.eq_ignore_ascii_case(b"basic")
                    || first_word.eq_ignore_ascii_case(b"token")
                    || first_word.eq_ignore_ascii_case(b"digest");
                if is_scheme {
                    let mut cred_start = val_end;
                    while cred_start < bytes.len() && bytes[cred_start] == b' ' {
                        cred_start += 1;
                    }
                    let mut cred_end = cred_start;
                    while cred_end < bytes.len()
                        && !matches!(
                            bytes[cred_end],
                            b'&' | b' '
                                | b'\t'
                                | b'\r'
                                | b'\n'
                                | b'"'
                                | b'\''
                                | b','
                                | b';'
                                | b')'
                                | b']'
                                | b'}'
                        )
                    {
                        cred_end += 1;
                    }
                    if cred_end > cred_start {
                        out.push_str(&input[val_start..val_end]);
                        out.push(' ');
                        out.push_str("<REDACTED>");
                        i = cred_end;
                        continue;
                    }
                }
            }
            if val_end > val_start {
                out.push_str("<REDACTED>");
                i = val_end;
            } else {
                i = val_start;
            }
            continue;
        }

        // 3. Well-known API key prefixes (`sk-`, `ghp_`, `gho_`, `github_pat_`, `AIza`, `AKIA`, etc.)
        let key_prefixes: &[&[u8]] = &[
            b"github_pat_",
            b"sk-ant-",
            b"sk-proj-",
            b"sk-",
            b"ghp_",
            b"gho_",
            b"ghu_",
            b"ghs_",
            b"AIza",
            b"xoxb-",
            b"xoxp-",
            b"AKIA",
        ];
        let mut matched_key = None;
        if i == 0 || !bytes[i - 1].is_ascii_alphanumeric() {
            for &pat in key_prefixes {
                if i + pat.len() <= bytes.len() && &bytes[i..i + pat.len()] == pat {
                    let mut end = i + pat.len();
                    while end < bytes.len() && is_token_char(bytes[end]) {
                        end += 1;
                    }
                    if end - (i + pat.len()) >= 8 {
                        matched_key = Some(end);
                        break;
                    }
                }
            }
        }
        if let Some(end) = matched_key {
            out.push_str("<REDACTED_KEY>");
            i = end;
            continue;
        }

        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Scrubs user home directory usernames, URL credentials, Bearer tokens, key-value secrets,
/// and common API key prefixes from diagnostic text.
pub fn redact_diagnostic_text(raw: &str, home_hint: Option<&str>) -> String {
    let cleaned = raw.replace('\0', "").replace("\r\n", "\n");
    let step1 = redact_posix_user_homes(&cleaned);
    let step2 = redact_windows_user_homes(&step1);
    let step3 = match home_hint {
        Some(h) if !h.trim().is_empty() => redact_home_hint(&step2, h),
        _ => step2,
    };
    let step4 = redact_url_credentials(&step3);
    redact_bearer_and_kv_secrets(&step4)
}

/// Renders a complete, redacted, GitHub-Issue-ready plain-text diagnostics report.
pub fn render_diagnostics_report(report: &DiagnosticsReport) -> String {
    let home = report.home_hint.as_deref();
    let scrub = |s: &str| redact_diagnostic_text(s, home);
    let scrub_inline = |s: &str| {
        let r = scrub(s);
        r.replace('\n', " ").trim().to_string()
    };

    let mut out = String::with_capacity(4096);
    out.push_str("# Lumen Diagnostics Report (Redacted)\n");
    out.push_str("# Privacy: contains version, hardware, status counts, and redacted runtime/error logs only.\n");
    out.push_str("# Excluded: search queries, file paths/names, document snippets, clipboard items, and credentials.\n\n");

    let _ = writeln!(out, "## Environment");
    let _ = writeln!(
        out,
        "- Generated At: {}",
        non_empty_or(&scrub_inline(&report.generated_at), "unknown")
    );
    let _ = writeln!(
        out,
        "- App Version: {} (build {})",
        non_empty_or(&scrub_inline(&report.app_version), "unknown"),
        non_empty_or(&scrub_inline(&report.app_build), "unknown")
    );
    let _ = writeln!(
        out,
        "- Platform: {} ({})",
        non_empty_or(&scrub_inline(&report.platform), "unknown"),
        non_empty_or(&scrub_inline(&report.arch), "unknown")
    );
    if let Some(translated) = report.rosetta_translated {
        let _ = writeln!(
            out,
            "- Rosetta 2 Translated: {}",
            if translated { "yes" } else { "no" }
        );
    }
    let _ = writeln!(
        out,
        "- OS Version: {}",
        non_empty_or(&scrub_inline(&report.os_version), "unknown")
    );
    if !report.cpu_model.trim().is_empty() || report.cpu_cores.is_some() {
        let cores = report
            .cpu_cores
            .map(|c| format!(" ({c} cores)"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "- CPU: {}{}",
            non_empty_or(&scrub_inline(&report.cpu_model), "unknown"),
            cores
        );
    }
    if !report.cpu_features.is_empty() {
        let feats: Vec<String> = report
            .cpu_features
            .iter()
            .map(|f| scrub_inline(f))
            .filter(|f| !f.is_empty())
            .collect();
        if !feats.is_empty() {
            let _ = writeln!(out, "- CPU Features: {}", feats.join(", "));
        }
    }
    if let Some(ram_mb) = report.ram_mb {
        let tier = if report.memory_tier.trim().is_empty() {
            String::new()
        } else {
            format!(" ({})", scrub_inline(&report.memory_tier))
        };
        let _ = writeln!(out, "- Memory: {} MiB{}", ram_mb, tier);
    }
    if let Some(gpu) = report
        .gpu_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(out, "- GPU / Compute: {}", scrub_inline(gpu));
    }
    if let Some(mode) = report
        .install_mode
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = writeln!(out, "- Install / Signing: {}", scrub_inline(mode));
    }

    for section in &report.sections {
        if section.rows.is_empty() {
            continue;
        }
        let _ = writeln!(
            out,
            "\n## {}",
            non_empty_or(&scrub_inline(&section.title), "Status")
        );
        for row in &section.rows {
            let label = scrub_inline(&row.label);
            let value = scrub_inline(&row.value);
            if !label.is_empty() {
                let _ = writeln!(out, "- {label}: {}", non_empty_or(&value, "-"));
            }
        }
    }

    if let Some(stderr) = report
        .gemma_stderr_tail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let redacted = truncate_utf8_tail(&scrub(stderr), MAX_EXCERPT_BYTES);
        let _ = writeln!(out, "\n## Last Gemma Runtime Error Output (Tail, Redacted)");
        let _ = writeln!(out, "```text\n{redacted}\n```");
    }

    if let Some(panic_tail) = report
        .panic_log_tail
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let redacted = truncate_utf8_tail(&scrub(panic_tail), MAX_EXCERPT_BYTES);
        let _ = writeln!(out, "\n## Recent Panic Log (Tail, Redacted)");
        let _ = writeln!(out, "```text\n{redacted}\n```");
    }

    let _ = writeln!(
        out,
        "\n## Recent Lifecycle & Error Events ({} entries)",
        report.events.len().min(MAX_RING_EVENTS)
    );
    if report.events.is_empty() {
        let _ = writeln!(
            out,
            "(no runtime errors or events recorded in this session)"
        );
    } else {
        let start = report.events.len().saturating_sub(MAX_RING_EVENTS);
        for ev in &report.events[start..] {
            let level = scrub_inline(&ev.level);
            let comp = scrub_inline(&ev.component);
            let msg = truncate_utf8_prefix(&scrub_inline(&ev.message), MAX_EVENT_MESSAGE_BYTES);
            let _ = writeln!(
                out,
                "[{}] [{}] [{}] {}",
                ev.ts_unix,
                non_empty_or(&level, "INFO"),
                non_empty_or(&comp, "app"),
                msg
            );
        }
    }

    out
}

fn non_empty_or<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.trim().is_empty() {
        fallback
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_scrubs_macos_windows_homes_urls_and_api_keys() {
        let raw = concat!(
            "Failed reading /Users/alice/Documents/secret.pdf and /private/Users/alice/Library/Lumen ",
            "and C:\\Users\\BobSmith\\AppData\\Local\\Lumen and c:/users/bobsmith/test.txt; ",
            "proxy https://admin:p@ssw0rd@proxy.local:7890/v1?api_key=abc123xyz&token=tok999; ",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig ",
            "keys sk-proj-1234567890abcdef ghp_1234567890abcdef AIzaSyD1234567890xyz"
        );
        let scrubbed = redact_diagnostic_text(raw, Some("/Users/alice"));
        assert!(
            !scrubbed.contains("alice"),
            "leaked macOS username: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("BobSmith"),
            "leaked Windows username: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("bobsmith"),
            "leaked lowercase Windows username: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("p@ssw0rd"),
            "leaked URL password: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("eyJhbGciOiJIUzI1NiJ9"),
            "leaked Bearer token: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("abc123xyz"),
            "leaked api_key param: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("tok999"),
            "leaked token param: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("sk-proj-1234567890"),
            "leaked OpenAI key: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("ghp_1234567890"),
            "leaked GitHub PAT: {scrubbed}"
        );
        assert!(
            !scrubbed.contains("AIzaSyD1234567890"),
            "leaked Google key: {scrubbed}"
        );
        assert!(scrubbed.contains("<HOME>/Documents/secret.pdf"));
        assert!(scrubbed.contains("and <HOME>/Library/Lumen"));
        assert!(scrubbed.contains("<HOME>\\AppData\\Local\\Lumen"));
        assert!(scrubbed.contains("https://<REDACTED>@proxy.local:7890/v1"));
        assert!(scrubbed.contains("Authorization: Bearer <REDACTED>"));
        assert!(scrubbed.contains("<REDACTED_KEY>"));
        assert_eq!(
            redact_diagnostic_text("Authorization: Basic dXNlcjpwYXNz", None),
            "Authorization: Basic <REDACTED>"
        );
    }

    #[test]
    fn ring_buffer_enforces_count_message_and_total_byte_caps() {
        let mut ring = DiagnosticRingBuffer::new();
        for i in 0..(MAX_RING_EVENTS + 40) {
            ring.push(i as u64, "ERROR", "gemma", format!("event #{i}"));
        }
        assert_eq!(ring.len(), MAX_RING_EVENTS);
        let snap = ring.snapshot();
        assert_eq!(snap.first().unwrap().ts_unix, 40);
        assert_eq!(snap.last().unwrap().ts_unix, (MAX_RING_EVENTS + 39) as u64);

        // Oversized UTF-8 message clamps cleanly without splitting multibyte chars.
        let mut chinese = DiagnosticRingBuffer::new();
        let big = "中文诊断信息".repeat(200);
        chinese.push(1, "WARN", "ocr", &big);
        let msg = &chinese.snapshot()[0].message;
        assert!(msg.len() <= MAX_EVENT_MESSAGE_BYTES);
        assert!(msg.ends_with("..."));

        // Total byte budget evicts oldest entries cleanly.
        let mut byte_ring = DiagnosticRingBuffer::new();
        let payload = "x".repeat(MAX_EVENT_MESSAGE_BYTES);
        for i in 0..MAX_RING_EVENTS {
            byte_ring.push(i as u64, "ERROR", "net", &payload);
        }
        let total: usize = byte_ring.snapshot().iter().map(|e| e.message.len()).sum();
        assert!(total <= MAX_RING_TOTAL_BYTES);
        assert!(byte_ring.len() < MAX_RING_EVENTS);
    }

    #[test]
    fn render_report_redacts_all_sections_tails_and_events_and_omits_home_hint() {
        let report = DiagnosticsReport {
            generated_at: "2026-12-15T03:00:00Z".into(),
            app_version: "0.12.1-rc.3".into(),
            app_build: "81".into(),
            platform: "macos".into(),
            arch: "x86_64".into(),
            rosetta_translated: Some(false),
            os_version: "macOS 14.7".into(),
            cpu_model: "Intel(R) Core(TM) i9-9880H".into(),
            cpu_cores: Some(16),
            cpu_features: vec!["AVX2".into(), "F16C".into(), "FMA".into()],
            ram_mb: Some(32768),
            memory_tier: "High".into(),
            gpu_summary: Some("AMD Radeon Pro 5500M".into()),
            install_mode: Some("ad-hoc".into()),
            home_hint: Some("/Users/secretperson".into()),
            sections: vec![DiagnosticSection {
                title: "Offline Gemma".into(),
                rows: vec![
                    DiagnosticRow::new("Backend", "CPU + Accelerate"),
                    DiagnosticRow::new(
                        "Last Error",
                        "failed loading /Users/secretperson/Library/Lumen/Gemma2 with Bearer topsecret999",
                    ),
                ],
            }],
            gemma_stderr_tail: Some(
                "dyld: /Users/secretperson/runtime/libggml.dylib not found".into(),
            ),
            panic_log_tail: None,
            events: vec![DiagnosticEvent {
                ts_unix: 1_797_300_000,
                level: "ERROR".into(),
                component: "gemma".into(),
                message: "startup failed with sk-1234567890abcdef".into(),
            }],
        };
        let rendered = render_diagnostics_report(&report);
        assert!(rendered.contains("# Lumen Diagnostics Report (Redacted)"));
        assert!(rendered.contains("Platform: macos (x86_64)"));
        assert!(rendered.contains("Rosetta 2 Translated: no"));
        assert!(rendered.contains("CPU Features: AVX2, F16C, FMA"));
        assert!(!rendered.contains("secretperson"));
        assert!(!rendered.contains("topsecret999"));
        assert!(!rendered.contains("sk-1234567890"));
        assert!(rendered.contains("<HOME>/Library/Lumen/Gemma2"));
        assert!(rendered.contains("Bearer <REDACTED>"));
        assert!(rendered.contains("<REDACTED_KEY>"));
    }

    #[test]
    fn utc_timestamp_and_filename_formatters_match_expected_dates() {
        assert_eq!(format_utc_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            default_diagnostics_filename(0),
            "Lumen-diagnostics-19700101-000000.txt"
        );
        // 2026-12-15T03:00:00Z = 1_797_303_600
        assert_eq!(format_utc_iso8601(1_797_303_600), "2026-12-15T03:00:00Z");
        assert_eq!(
            default_diagnostics_filename(1_797_303_600),
            "Lumen-diagnostics-20261215-030000.txt"
        );
    }
}
