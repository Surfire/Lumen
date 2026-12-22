//! User text snippets library with single-pass non-recursive variable expansion,
//! UTF-8 safe byte capping (`INV-74`), and corruption-safe envelope loading (`INV-73`).

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum UTF-8 byte cap applied to `{{clipboard}}` during template expansion (`16 KiB`, `INV-74`).
pub const MAX_TEMPLATE_CLIPBOARD_BYTES: usize = 16 * 1024;
/// Maximum UTF-8 byte cap stored per saved snippet body (`32 KiB`, `INV-74`).
pub const MAX_SNIPPET_CONTENT_BYTES: usize = 32 * 1024;
/// Maximum envelope JSON file size read from disk (`16 MiB`).
pub const MAX_SNIPPET_ENVELOPE_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum absolute signed day offset accepted by `{{date+Nd}}` / `{{date-Nd}}` (~100 years).
pub const MAX_DATE_OFFSET_DAYS: i64 = 36_500;
/// Maximum rolling keystroke buffer capacity in Unicode scalars (volatile memory only).
pub const MAX_TRIGGER_BUFFER_CHARS: usize = 64;
/// Default idle timeout (in milliseconds) after which the rolling keystroke buffer clears.
pub const DEFAULT_TRIGGER_IDLE_TIMEOUT_MS: u64 = 5_000;

/// Built-in launcher command verbs reserved from use as snippet aliases.
pub const RESERVED_VERBS: &[&str] = &["qa", "tr", "translate", "img", "cb", "clip", "win"];

static SNIPPET_SEQ: AtomicU64 = AtomicU64::new(1);

/// Civil local wall-clock timestamp `(year, month, day, hour, minute)` for deterministic expansion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes without ever splitting a
/// multi-byte UTF-8 scalar (`INV-74`).
pub fn truncate_utf8_boundary(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Caps `text` to `max_bytes` on a UTF-8 scalar boundary and returns `None` if whitespace-only.
pub fn bounded_non_empty_text(text: &str, max_bytes: usize) -> Option<String> {
    let bounded = truncate_utf8_boundary(text, max_bytes);
    if bounded.trim().is_empty() {
        None
    } else {
        Some(bounded.to_string())
    }
}

/// Normalizes a snippet alias (`trim` + `lowercase`, `1..=32` chars, no whitespace/control).
pub fn normalize_alias(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_lowercase();
    let len = trimmed.chars().count();
    if len == 0 || len > 32 {
        return None;
    }
    if trimmed
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return None;
    }
    Some(trimmed)
}

/// Result of expanding a snippet template, including optional caret movement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandedTemplate {
    pub text: String,
    pub cursor_left_arrows: usize,
}

/// Howard Hinnant's civil-to-days algorithm (proleptic Gregorian calendar).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Howard Hinnant's days-to-civil algorithm (proleptic Gregorian calendar).
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m, d)
}

fn format_date_with_offset(now: LocalDateTime, offset_days: i64) -> String {
    if offset_days == 0 {
        return format!("{:04}-{:02}-{:02}", now.year, now.month, now.day);
    }
    let base_days = days_from_civil(now.year, now.month, now.day);
    let (year, month, day) = civil_from_days(base_days + offset_days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Parses a signed day-offset date token at the start of `rest`, such as `{{date+7d}}` or
/// `{{date-1d}}`, returning `(signed_days, consumed_byte_len)`.
fn parse_date_offset_token(rest: &str) -> Option<(i64, usize)> {
    let after_prefix = rest.strip_prefix("{{date")?;
    let bytes = after_prefix.as_bytes();
    let sign = match *bytes.first()? {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return None,
    };
    let mut pos = 1usize;
    let mut value: i64 = 0;
    let mut digit_count = 0usize;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        let d = i64::from(bytes[pos] - b'0');
        value = value.checked_mul(10)?.checked_add(d)?;
        if value > MAX_DATE_OFFSET_DAYS {
            return None;
        }
        digit_count += 1;
        pos += 1;
    }
    if digit_count == 0 {
        return None;
    }
    if !after_prefix[pos..].starts_with("d}}") {
        return None;
    }
    let consumed = "{{date".len() + pos + "d}}".len();
    Some((sign * value, consumed))
}

/// Counts left-arrow keypresses needed to move the caret from the end of `suffix` back to its
/// start, counting each Unicode scalar as 1 step and normalizing `\r\n` to 1 step (matching
/// Espanso `cursor_hint.rs`).
fn count_cursor_left_arrows(suffix: &str) -> usize {
    let mut count = 0usize;
    let mut chars = suffix.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        count += 1;
    }
    count
}

/// Returns `true` when `text` contains at least one supported template variable or cursor token.
pub fn contains_template_variables(text: &str) -> bool {
    if text.contains("$|$") {
        return true;
    }
    if !text.contains("{{") {
        return false;
    }
    if [
        "{{date}}",
        "{{time}}",
        "{{datetime}}",
        "{{clipboard}}",
        "{{cursor}}",
    ]
    .iter()
    .any(|token| text.contains(token))
    {
        return true;
    }
    let mut idx = 0usize;
    while let Some(rel) = text[idx..].find("{{date") {
        let start = idx + rel;
        if parse_date_offset_token(&text[start..]).is_some() {
            return true;
        }
        idx = start + 2;
    }
    false
}

/// Expands `{{date}}`, `{{date+Nd}}`, `{{date-Nd}}`, `{{time}}`, `{{datetime}}`,
/// `{{clipboard}}`, `{{cursor}}`, and `$|$` in a single strictly non-recursive pass,
/// returning both the expanded text and the left-arrow count to place the caret at the
/// first cursor marker.
///
/// - Any variable or cursor syntax present inside `clipboard_text` is copied verbatim and
///   never re-evaluated.
/// - `{{clipboard}}` is capped at `16 KiB` on a UTF-8 scalar boundary (`INV-74`).
/// - Sequences like `{{{date}}}` emit `{` and expand `{{date}}`.
pub fn expand_template_with_cursor(
    template: &str,
    clipboard_text: Option<&str>,
    now: LocalDateTime,
) -> ExpandedTemplate {
    if !template.contains("{{") && !template.contains("$|$") {
        return ExpandedTemplate {
            text: template.to_string(),
            cursor_left_arrows: 0,
        };
    }

    let mut date_cache: Option<String> = None;
    let mut time_cache: Option<String> = None;
    let mut datetime_cache: Option<String> = None;
    let mut clipboard_cache: Option<&str> = None;
    let mut cursor_byte_offset: Option<usize> = None;

    let mut out = String::with_capacity(template.len());
    let mut idx = 0usize;
    let bytes = template.as_bytes();

    while idx < bytes.len() {
        let rest_all = &template[idx..];
        let next_brace = rest_all.find("{{");
        let next_espanso = rest_all.find("$|$");
        let next_rel = match (next_brace, next_espanso) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(rel) = next_rel else {
            out.push_str(rest_all);
            break;
        };
        out.push_str(&template[idx..idx + rel]);
        idx += rel;
        let rest = &template[idx..];

        if rest.starts_with("$|$") {
            if cursor_byte_offset.is_none() {
                cursor_byte_offset = Some(out.len());
            }
            idx += "$|$".len();
        } else if rest.starts_with("{{cursor}}") {
            if cursor_byte_offset.is_none() {
                cursor_byte_offset = Some(out.len());
            }
            idx += "{{cursor}}".len();
        } else if rest.starts_with("{{date}}") {
            let val = date_cache
                .get_or_insert_with(|| format!("{:04}-{:02}-{:02}", now.year, now.month, now.day));
            out.push_str(val);
            idx += "{{date}}".len();
        } else if let Some((offset_days, consumed)) = parse_date_offset_token(rest) {
            out.push_str(&format_date_with_offset(now, offset_days));
            idx += consumed;
        } else if rest.starts_with("{{time}}") {
            let val =
                time_cache.get_or_insert_with(|| format!("{:02}:{:02}", now.hour, now.minute));
            out.push_str(val);
            idx += "{{time}}".len();
        } else if rest.starts_with("{{datetime}}") {
            let val = datetime_cache.get_or_insert_with(|| {
                format!(
                    "{:04}-{:02}-{:02} {:02}:{:02}",
                    now.year, now.month, now.day, now.hour, now.minute
                )
            });
            out.push_str(val);
            idx += "{{datetime}}".len();
        } else if rest.starts_with("{{clipboard}}") {
            let val = *clipboard_cache.get_or_insert_with(|| {
                truncate_utf8_boundary(clipboard_text.unwrap_or(""), MAX_TEMPLATE_CLIPBOARD_BYTES)
            });
            out.push_str(val);
            idx += "{{clipboard}}".len();
        } else {
            // Advance by one scalar (either `{` or `$`) so sequences like `{{{date}}}` work.
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            idx += ch.len_utf8();
        }
    }

    let cursor_left_arrows =
        cursor_byte_offset.map_or(0, |pos| count_cursor_left_arrows(&out[pos..]));
    ExpandedTemplate {
        text: out,
        cursor_left_arrows,
    }
}

/// Expands `{{date}}`, `{{date+Nd}}`, `{{date-Nd}}`, `{{time}}`, `{{datetime}}`,
/// `{{clipboard}}`, `{{cursor}}`, and `$|$` in a single strictly non-recursive pass,
/// returning the expanded text.
pub fn expand_template(template: &str, clipboard_text: Option<&str>, now: LocalDateTime) -> String {
    expand_template_with_cursor(template, clipboard_text, now).text
}

/// Persisted user-authored reusable snippet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSnippet {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub alias: String,
    pub content: String,
    #[serde(default, alias = "pinnedToHome")]
    pub pinned_to_home: bool,
    #[serde(default, alias = "autoExpand")]
    pub auto_expand: bool,
    #[serde(default, alias = "createdAt")]
    pub created_at: u64,
    #[serde(default, alias = "updatedAt")]
    pub updated_at: u64,
    #[serde(default, alias = "lastUsedAt")]
    pub last_used_at: Option<u64>,
}

impl SavedSnippet {
    /// Returns the explicit title if non-empty, otherwise the first non-empty line of content,
    /// falling back to `alias`.
    pub fn display_title(&self) -> String {
        let trimmed = self.title.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
        if let Some(first_line) = self
            .content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
        {
            return first_line.to_string();
        }
        self.alias.clone()
    }
}

/// On-disk JSON envelope (supports both modern envelope and legacy array format).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetEnvelope {
    #[serde(default, alias = "migratedLegacyClipboard")]
    pub migrated_legacy_clipboard: bool,
    #[serde(default)]
    pub snippets: Vec<SavedSnippet>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawSnippetFile {
    Envelope(SnippetEnvelope),
    LegacyList(Vec<SavedSnippet>),
}

/// Result of inspecting/loading `snippets.json` on startup (`INV-73`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetLoadStatus {
    /// File did not exist yet (fresh library; safe to persist future writes).
    Missing,
    /// File existed and decoded cleanly.
    Loaded,
    /// File existed but failed to read/parse; writes are blocked to prevent silent overwrite.
    Corrupted(String),
}

/// Outcome of creating or updating a snippet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnippetSaveOutcome {
    Saved(SavedSnippet),
    EmptyContent,
    InvalidAlias,
    ReservedAlias(String),
    AliasInUse(String),
    StorageBlockedCorrupted,
    StorageFailed(String),
}

/// Corruption-safe persistent snippet library (`INV-73`, `INV-74`).
#[derive(Clone, Debug)]
pub struct SnippetLibrary {
    path: PathBuf,
    snippets: Vec<SavedSnippet>,
    migrated_legacy_clipboard: bool,
    load_status: SnippetLoadStatus,
}

impl SnippetLibrary {
    /// Loads `snippets.json` from `path`, distinguishing missing files from corrupted or
    /// unreadable files (`INV-73`) so corrupt user data is never silently overwritten.
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        match Self::read_envelope(&path) {
            Ok(Some(envelope)) => Self {
                path,
                snippets: envelope.snippets,
                migrated_legacy_clipboard: envelope.migrated_legacy_clipboard,
                load_status: SnippetLoadStatus::Loaded,
            },
            Ok(None) => Self {
                path,
                snippets: Vec::new(),
                migrated_legacy_clipboard: false,
                load_status: SnippetLoadStatus::Missing,
            },
            Err(err) => Self {
                path,
                snippets: Vec::new(),
                migrated_legacy_clipboard: false,
                load_status: SnippetLoadStatus::Corrupted(err.to_string()),
            },
        }
    }

    fn read_envelope(path: &Path) -> Result<Option<SnippetEnvelope>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).context("failed to stat snippets file"),
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("snippets path is not a regular file");
        }
        if meta.len() > MAX_SNIPPET_ENVELOPE_BYTES {
            bail!("snippets file exceeds {MAX_SNIPPET_ENVELOPE_BYTES} byte limit");
        }
        let bytes = fs::read(path).context("failed to read snippets file")?;
        let parsed: RawSnippetFile =
            serde_json::from_slice(&bytes).context("corrupted snippets JSON")?;
        let envelope = match parsed {
            RawSnippetFile::Envelope(env) => env,
            RawSnippetFile::LegacyList(snippets) => SnippetEnvelope {
                migrated_legacy_clipboard: false,
                snippets,
            },
        };
        Ok(Some(envelope))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_status(&self) -> &SnippetLoadStatus {
        &self.load_status
    }

    /// Returns `true` when initial load failed due to corruption/I/O error (`INV-73`).
    pub fn is_storage_blocked(&self) -> bool {
        matches!(self.load_status, SnippetLoadStatus::Corrupted(_))
    }

    pub fn migrated_legacy_clipboard(&self) -> bool {
        self.migrated_legacy_clipboard
    }

    pub fn snippets(&self) -> &[SavedSnippet] {
        &self.snippets
    }

    pub fn get(&self, id: &str) -> Option<&SavedSnippet> {
        self.snippets.iter().find(|s| s.id == id)
    }

    /// Returns snippets pinned to home, ordered by most recently used/updated first.
    pub fn home_items(&self) -> Vec<&SavedSnippet> {
        let mut pinned: Vec<&SavedSnippet> =
            self.snippets.iter().filter(|s| s.pinned_to_home).collect();
        pinned.sort_by(|lhs, rhs| {
            let lhs_ts = lhs.last_used_at.unwrap_or(lhs.updated_at);
            let rhs_ts = rhs.last_used_at.unwrap_or(rhs.updated_at);
            rhs_ts.cmp(&lhs_ts).then_with(|| lhs.id.cmp(&rhs.id))
        });
        pinned
    }

    /// Creates or updates a snippet with validation and atomic persistence (`INV-73`, `INV-74`).
    pub fn upsert(
        &mut self,
        id: Option<&str>,
        alias: &str,
        title: &str,
        content: &str,
        pinned_to_home: bool,
        now_secs: u64,
    ) -> SnippetSaveOutcome {
        let existing_auto_expand = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|target| self.snippets.iter().find(|s| s.id == target))
            .is_some_and(|s| s.auto_expand);
        self.upsert_with_auto_expand(
            id,
            alias,
            title,
            content,
            pinned_to_home,
            existing_auto_expand,
            now_secs,
        )
    }

    /// Creates or updates a snippet with explicit `auto_expand` opt-in metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_with_auto_expand(
        &mut self,
        id: Option<&str>,
        alias: &str,
        title: &str,
        content: &str,
        pinned_to_home: bool,
        auto_expand: bool,
        now_secs: u64,
    ) -> SnippetSaveOutcome {
        if self.is_storage_blocked() {
            return SnippetSaveOutcome::StorageBlockedCorrupted;
        }
        let Some(bounded_content) = bounded_non_empty_text(content, MAX_SNIPPET_CONTENT_BYTES)
        else {
            return SnippetSaveOutcome::EmptyContent;
        };
        let Some(normalized_alias) = normalize_alias(alias) else {
            return SnippetSaveOutcome::InvalidAlias;
        };
        if RESERVED_VERBS.contains(&normalized_alias.as_str()) {
            return SnippetSaveOutcome::ReservedAlias(normalized_alias);
        }

        let target_id = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let seq = SNIPPET_SEQ.fetch_add(1, Ordering::Relaxed);
                format!("snip-{now_secs}-{seq}")
            });

        if self
            .snippets
            .iter()
            .any(|s| s.alias == normalized_alias && s.id != target_id)
        {
            return SnippetSaveOutcome::AliasInUse(normalized_alias);
        }

        let trimmed_title = title.trim().to_string();
        let mut next = self.snippets.clone();
        let saved = if let Some(idx) = next.iter().position(|s| s.id == target_id) {
            let existing = &mut next[idx];
            existing.alias = normalized_alias;
            existing.title = trimmed_title;
            existing.content = bounded_content;
            existing.pinned_to_home = pinned_to_home;
            existing.auto_expand = auto_expand;
            existing.updated_at = now_secs;
            existing.clone()
        } else {
            let created = SavedSnippet {
                id: target_id,
                title: trimmed_title,
                alias: normalized_alias,
                content: bounded_content,
                pinned_to_home,
                auto_expand,
                created_at: now_secs,
                updated_at: now_secs,
                last_used_at: None,
            };
            next.insert(0, created.clone());
            created
        };

        match self.commit(self.migrated_legacy_clipboard, next) {
            Ok(()) => SnippetSaveOutcome::Saved(saved),
            Err(err) => SnippetSaveOutcome::StorageFailed(err.to_string()),
        }
    }

    pub fn toggle_auto_expand(&mut self, id: &str, now_secs: u64) -> Result<Option<bool>> {
        if self.is_storage_blocked() {
            bail!("snippet persistence blocked after initial load failure");
        }
        let Some(idx) = self.snippets.iter().position(|s| s.id == id) else {
            return Ok(None);
        };
        let mut next = self.snippets.clone();
        next[idx].auto_expand = !next[idx].auto_expand;
        next[idx].updated_at = now_secs;
        let enabled = next[idx].auto_expand;
        self.commit(self.migrated_legacy_clipboard, next)?;
        Ok(Some(enabled))
    }

    /// Returns active inline trigger rules for snippets that opted into `auto_expand`.
    pub fn auto_expand_triggers(&self) -> Vec<TriggerRule> {
        self.snippets
            .iter()
            .filter(|s| s.auto_expand)
            .map(|s| TriggerRule {
                id: s.id.clone(),
                alias: s.alias.clone(),
            })
            .collect()
    }

    pub fn remove(&mut self, id: &str) -> Result<bool> {
        if self.is_storage_blocked() {
            bail!("snippet persistence blocked after initial load failure");
        }
        if !self.snippets.iter().any(|s| s.id == id) {
            return Ok(false);
        }
        let mut next = self.snippets.clone();
        next.retain(|s| s.id != id);
        self.commit(self.migrated_legacy_clipboard, next)?;
        Ok(true)
    }

    pub fn toggle_pin(&mut self, id: &str, now_secs: u64) -> Result<Option<bool>> {
        if self.is_storage_blocked() {
            bail!("snippet persistence blocked after initial load failure");
        }
        let Some(idx) = self.snippets.iter().position(|s| s.id == id) else {
            return Ok(None);
        };
        let mut next = self.snippets.clone();
        next[idx].pinned_to_home = !next[idx].pinned_to_home;
        next[idx].updated_at = now_secs;
        let pinned = next[idx].pinned_to_home;
        self.commit(self.migrated_legacy_clipboard, next)?;
        Ok(Some(pinned))
    }

    pub fn note_used(&mut self, id: &str, now_secs: u64) -> Result<bool> {
        if self.is_storage_blocked() {
            bail!("snippet persistence blocked after initial load failure");
        }
        let Some(idx) = self.snippets.iter().position(|s| s.id == id) else {
            return Ok(false);
        };
        let mut next = self.snippets.clone();
        next[idx].last_used_at = Some(now_secs);
        self.commit(self.migrated_legacy_clipboard, next)?;
        Ok(true)
    }

    /// Marks legacy migration complete and persists atomically (blocked when corrupted, `INV-73`).
    pub fn mark_legacy_migrated(&mut self) -> Result<()> {
        if self.is_storage_blocked() {
            bail!("snippet migration blocked after initial load failure");
        }
        if self.migrated_legacy_clipboard {
            return Ok(());
        }
        let next = self.snippets.clone();
        self.commit(true, next)
    }

    /// Searches snippets by `query`, prioritizing exact alias (108), alias prefix (84),
    /// then alias/title substring (62), ordered by score then recency.
    pub fn search(&self, query: &str, limit: usize) -> Vec<(&SavedSnippet, i32)> {
        let term = query.trim().to_lowercase();
        if term.is_empty() || limit == 0 {
            return Vec::new();
        }
        let term_chars = term.chars().count();

        let mut scored: Vec<(&SavedSnippet, i32)> = self
            .snippets
            .iter()
            .filter_map(|snippet| {
                let score = if snippet.alias == term {
                    108
                } else if term_chars >= 2 && snippet.alias.starts_with(&term) {
                    84
                } else if term_chars >= 2
                    && (snippet.alias.contains(&term)
                        || snippet.display_title().to_lowercase().contains(&term))
                {
                    62
                } else {
                    return None;
                };
                Some((snippet, score))
            })
            .collect();

        scored.sort_by(|(lhs, lhs_score), (rhs, rhs_score)| {
            rhs_score.cmp(lhs_score).then_with(|| {
                let lhs_ts = lhs.last_used_at.unwrap_or(lhs.updated_at);
                let rhs_ts = rhs.last_used_at.unwrap_or(rhs.updated_at);
                rhs_ts
                    .cmp(&lhs_ts)
                    .then_with(|| lhs.alias.cmp(&rhs.alias))
                    .then_with(|| lhs.id.cmp(&rhs.id))
            })
        });
        scored.truncate(limit);
        scored
    }

    fn commit(&mut self, migrated: bool, next_snippets: Vec<SavedSnippet>) -> Result<()> {
        if self.is_storage_blocked() {
            bail!("snippet persistence blocked after initial load failure");
        }
        let envelope = SnippetEnvelope {
            migrated_legacy_clipboard: migrated,
            snippets: next_snippets,
        };
        write_envelope_atomic(&self.path, &envelope)?;
        self.migrated_legacy_clipboard = envelope.migrated_legacy_clipboard;
        self.snippets = envelope.snippets;
        self.load_status = SnippetLoadStatus::Loaded;
        Ok(())
    }
}

fn write_envelope_atomic(path: &Path, envelope: &SnippetEnvelope) -> Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).context("failed to create snippets directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        bail!("refusing to overwrite non-regular snippets file");
    }

    let mut payload = serde_json::to_vec_pretty(envelope)?;
    payload.push(b'\n');

    let seq = SNIPPET_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("snippets.json");
    let tmp_path = path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = (|| -> Result<()> {
        let mut f = opts.open(&tmp_path).context("failed to create temp file")?;
        f.write_all(&payload)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).context("failed to atomically replace snippets file");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared Pure-Rust Rolling Keystroke Buffer & Boundary-Aware Trigger Matcher
// ---------------------------------------------------------------------------

/// Opt-in snippet trigger rule registered with [`SnippetTriggerMatcher`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerRule {
    pub id: String,
    pub alias: String,
}

/// Keystroke event fed into [`SnippetTriggerMatcher`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeystrokeEvent {
    Char(char),
    Backspace,
    Reset,
}

/// Matched inline snippet trigger returned by [`SnippetTriggerMatcher::push_key`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerMatch {
    pub snippet_id: String,
    pub alias: String,
    /// Number of Unicode scalars in the matched trigger keyword itself.
    pub trigger_chars: usize,
    /// Trailing word delimiter that fired the match, if any.
    pub delimiter: Option<char>,
    /// Total number of backspaces required to erase both the trigger and its trailing delimiter.
    pub delete_count: usize,
}

#[derive(Clone, Debug)]
struct CompiledTrigger {
    id: String,
    alias: String,
    chars: Vec<char>,
}

/// Returns `true` when `ch` is a trailing word delimiter that commits an inline trigger match.
pub fn is_trigger_delimiter(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}' | '"' | '\''
        )
}

/// Returns `true` when `prev` (the character immediately before a trigger in the rolling buffer)
/// forms a valid leading word boundary for a trigger starting with `first_trigger_char`.
fn is_leading_boundary(prev: Option<char>, first_trigger_char: char) -> bool {
    match prev {
        None => true,
        Some(c) if c.is_whitespace() => true,
        Some(c) if first_trigger_char.is_alphanumeric() => !c.is_alphanumeric() && c != '_',
        Some(c) => matches!(c, '(' | '[' | '{' | '"' | '\'' | ','),
    }
}

/// Volatile in-memory rolling keystroke buffer and boundary-aware inline trigger matcher.
///
/// Security & privacy invariants:
/// - Typed characters stay strictly in volatile memory (never logged or persisted).
/// - Buffer clears automatically on `Reset` (focus change / click / navigation) and idle timeout.
#[derive(Clone, Debug)]
pub struct SnippetTriggerMatcher {
    triggers: Vec<CompiledTrigger>,
    buffer: Vec<char>,
    last_key_ms: Option<u64>,
    idle_timeout_ms: u64,
    max_buffer_chars: usize,
}

impl Default for SnippetTriggerMatcher {
    fn default() -> Self {
        Self::new(DEFAULT_TRIGGER_IDLE_TIMEOUT_MS)
    }
}

impl SnippetTriggerMatcher {
    pub fn new(idle_timeout_ms: u64) -> Self {
        Self {
            triggers: Vec::new(),
            buffer: Vec::with_capacity(MAX_TRIGGER_BUFFER_CHARS),
            last_key_ms: None,
            idle_timeout_ms: if idle_timeout_ms == 0 {
                DEFAULT_TRIGGER_IDLE_TIMEOUT_MS
            } else {
                idle_timeout_ms
            },
            max_buffer_chars: MAX_TRIGGER_BUFFER_CHARS,
        }
    }

    /// Replaces the active trigger set with normalized opt-in rules, sorted longest-first.
    pub fn set_triggers(&mut self, rules: Vec<TriggerRule>) {
        let mut compiled: Vec<CompiledTrigger> = rules
            .into_iter()
            .filter_map(|rule| {
                let id = rule.id.trim().to_string();
                let alias = normalize_alias(&rule.alias)?;
                if id.is_empty() || RESERVED_VERBS.contains(&alias.as_str()) {
                    return None;
                }
                let chars: Vec<char> = alias.chars().collect();
                if chars.is_empty() {
                    return None;
                }
                Some(CompiledTrigger { id, alias, chars })
            })
            .collect();
        // Longest trigger wins; deterministic tie-break by alias then id.
        compiled.sort_by(|lhs, rhs| {
            rhs.chars
                .len()
                .cmp(&lhs.chars.len())
                .then_with(|| lhs.alias.cmp(&rhs.alias))
                .then_with(|| lhs.id.cmp(&rhs.id))
        });
        compiled.dedup_by(|a, b| a.alias == b.alias);
        self.triggers = compiled;
        self.reset();
    }

    pub fn trigger_count(&self) -> usize {
        self.triggers.len()
    }

    pub fn buffer_len(&self) -> usize {
        self.buffer.len()
    }

    /// Clears the volatile rolling buffer (call on focus change, mouse click, or pause).
    pub fn reset(&mut self) {
        self.buffer.clear();
        self.last_key_ms = None;
    }

    /// Processes a single keystroke event at monotonic timestamp `now_ms`.
    pub fn push_key(&mut self, event: KeystrokeEvent, now_ms: u64) -> Option<TriggerMatch> {
        if self.triggers.is_empty() {
            self.reset();
            return None;
        }
        if let Some(prev_ms) = self.last_key_ms
            && now_ms.saturating_sub(prev_ms) > self.idle_timeout_ms
        {
            self.buffer.clear();
        }

        match event {
            KeystrokeEvent::Reset => {
                self.reset();
                None
            }
            KeystrokeEvent::Backspace => {
                self.buffer.pop();
                self.last_key_ms = Some(now_ms);
                None
            }
            KeystrokeEvent::Char(ch) => {
                if ch.is_control() && ch != '\t' && ch != '\n' && ch != '\r' {
                    self.reset();
                    return None;
                }
                self.last_key_ms = Some(now_ms);

                if is_trigger_delimiter(ch) {
                    if let Some(matched) = self.match_suffix_before_delimiter(ch) {
                        self.reset();
                        return Some(matched);
                    }
                    self.push_folded_char(ch);
                    return None;
                }

                self.push_folded_char(ch);
                None
            }
        }
    }

    fn push_folded_char(&mut self, ch: char) {
        for lower in ch.to_lowercase() {
            if self.buffer.len() >= self.max_buffer_chars {
                let excess = self.buffer.len() + 1 - self.max_buffer_chars;
                self.buffer.drain(..excess);
            }
            self.buffer.push(lower);
        }
    }

    fn match_suffix_before_delimiter(&self, delimiter: char) -> Option<TriggerMatch> {
        let buf_len = self.buffer.len();
        if buf_len == 0 {
            return None;
        }
        for trigger in &self.triggers {
            let trig_len = trigger.chars.len();
            if trig_len > buf_len {
                continue;
            }
            let start = buf_len - trig_len;
            if self.buffer[start..] != trigger.chars[..] {
                continue;
            }
            let prev = if start > 0 {
                Some(self.buffer[start - 1])
            } else {
                None
            };
            if !is_leading_boundary(prev, trigger.chars[0]) {
                continue;
            }
            return Some(TriggerMatch {
                snippet_id: trigger.id.clone(),
                alias: trigger.alias.clone(),
                trigger_chars: trig_len,
                delimiter: Some(delimiter),
                delete_count: trig_len + 1,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_now() -> LocalDateTime {
        LocalDateTime {
            year: 2026,
            month: 12,
            day: 21,
            hour: 9,
            minute: 5,
        }
    }

    #[test]
    fn expand_template_supports_cursor_and_espanso_hint_with_unicode_and_crlf() {
        let now = sample_now();

        let res = expand_template_with_cursor("Hello {{cursor}}world!", None, now);
        assert_eq!(res.text, "Hello world!");
        assert_eq!(res.cursor_left_arrows, 6);

        let espanso = expand_template_with_cursor("Dear $|$ — thanks!", None, now);
        assert_eq!(espanso.text, "Dear  — thanks!");
        assert_eq!(espanso.cursor_left_arrows, " — thanks!".chars().count());

        // CJK + emoji scalars count as exact Unicode scalar count.
        let unicode = expand_template_with_cursor("你好{{cursor}}世界🚀", None, now);
        assert_eq!(unicode.text, "你好世界🚀");
        assert_eq!(unicode.cursor_left_arrows, 3);

        // CRLF counts as 1 left-arrow move per newline (matching Espanso cursor_hint.rs).
        let crlf = expand_template_with_cursor("A{{cursor}}\r\nB\r\nC", None, now);
        assert_eq!(crlf.text, "A\r\nB\r\nC");
        assert_eq!(crlf.cursor_left_arrows, 4); // \r\n, B, \r\n, C

        // Cursor at end yields 0 left arrows; cursor at start yields full scalar length.
        let at_end = expand_template_with_cursor("Done{{cursor}}", None, now);
        assert_eq!(at_end.text, "Done");
        assert_eq!(at_end.cursor_left_arrows, 0);

        let at_start = expand_template_with_cursor("$|$abc", None, now);
        assert_eq!(at_start.text, "abc");
        assert_eq!(at_start.cursor_left_arrows, 3);

        assert!(contains_template_variables("Hi {{cursor}}"));
        assert!(contains_template_variables("Hi $|$"));
    }

    #[test]
    fn expand_template_supports_signed_date_offsets_and_leap_years() {
        let now = LocalDateTime {
            year: 2026,
            month: 12,
            day: 28,
            hour: 10,
            minute: 0,
        };
        assert_eq!(
            expand_template("Next week: {{date+7d}}, yesterday: {{date-1d}}", None, now),
            "Next week: 2027-01-04, yesterday: 2026-12-27"
        );
        assert_eq!(
            expand_template("{{date+0d}} {{date-0d}}", None, now),
            "2026-12-28 2026-12-28"
        );

        // Leap year 2024 vs non-leap year 2025.
        let leap = LocalDateTime {
            year: 2024,
            month: 2,
            day: 28,
            hour: 0,
            minute: 0,
        };
        assert_eq!(expand_template("{{date+1d}}", None, leap), "2024-02-29");
        assert_eq!(expand_template("{{date+2d}}", None, leap), "2024-03-01");

        let non_leap = LocalDateTime {
            year: 2025,
            month: 2,
            day: 28,
            hour: 0,
            minute: 0,
        };
        assert_eq!(expand_template("{{date+1d}}", None, non_leap), "2025-03-01");

        // Invalid date offset tokens stay verbatim.
        assert_eq!(
            expand_template(
                "{{date+}} {{date+7}} {{date+abc}} {{date+999999d}}",
                None,
                now
            ),
            "{{date+}} {{date+7}} {{date+abc}} {{date+999999d}}"
        );
        assert!(contains_template_variables("Due {{date+7d}}"));
        assert!(contains_template_variables("Due {{date-1d}}"));
        assert!(!contains_template_variables("Bad {{date+7}}"));
    }

    #[test]
    fn expand_template_is_non_recursive_for_clipboard_cursor_and_date_offsets() {
        let now = sample_now();
        let clip = "nested {{date+7d}} {{cursor}} $|$ {{clipboard}}";
        let res =
            expand_template_with_cursor("Body: {{clipboard}} -> {{cursor}}end", Some(clip), now);
        assert_eq!(
            res.text,
            "Body: nested {{date+7d}} {{cursor}} $|$ {{clipboard}} -> end"
        );
        // Only the template's own {{cursor}} counts; clipboard's {{cursor}} / $|$ is ignored.
        assert_eq!(res.cursor_left_arrows, 3);

        // 16 KiB UTF-8 boundary cap preserved.
        let huge = "测".repeat(6_000);
        let capped = expand_template_with_cursor("{{clipboard}}", Some(&huge), now);
        assert!(capped.text.len() <= MAX_TEMPLATE_CLIPBOARD_BYTES);
        assert_eq!(capped.text.len() % 3, 0);
        assert_eq!(capped.cursor_left_arrows, 0);
    }

    #[test]
    fn trigger_matcher_enforces_word_boundaries_backspace_and_timeouts() {
        let mut matcher = SnippetTriggerMatcher::new(5_000);
        matcher.set_triggers(vec![
            TriggerRule {
                id: "s1".to_string(),
                alias: "sig".to_string(),
            },
            TriggerRule {
                id: "s2".to_string(),
                alias: "!addr".to_string(),
            },
        ]);

        // Typing "mysig " must NOT trigger "sig" (missing leading boundary).
        let mut t = 1_000u64;
        for ch in "mysig ".chars() {
            assert!(matcher.push_key(KeystrokeEvent::Char(ch), t).is_none());
            t += 50;
        }

        // Typing "sig " after a space DOES trigger "sig".
        assert!(matcher.push_key(KeystrokeEvent::Char('s'), t).is_none());
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('i'), t + 40)
                .is_none()
        );
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('x'), t + 80)
                .is_none()
        );
        // Backspace fixes typo 'x' -> 'g'.
        assert!(
            matcher
                .push_key(KeystrokeEvent::Backspace, t + 120)
                .is_none()
        );
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('g'), t + 160)
                .is_none()
        );
        let matched = matcher
            .push_key(KeystrokeEvent::Char(' '), t + 200)
            .expect("expected 'sig ' to match");
        assert_eq!(matched.snippet_id, "s1");
        assert_eq!(matched.alias, "sig");
        assert_eq!(matched.trigger_chars, 3);
        assert_eq!(matched.delimiter, Some(' '));
        assert_eq!(matched.delete_count, 4);
        assert_eq!(matcher.buffer_len(), 0);

        // Non-alphanumeric prefix "!addr" matches at start of buffer or after space,
        // and case-insensitively ("!ADDR.").
        for ch in "!ADDR".chars() {
            assert!(
                matcher
                    .push_key(KeystrokeEvent::Char(ch), t + 500)
                    .is_none()
            );
        }
        let addr_match = matcher
            .push_key(KeystrokeEvent::Char('.'), t + 550)
            .expect("expected '!ADDR.' to match");
        assert_eq!(addr_match.snippet_id, "s2");
        assert_eq!(addr_match.delete_count, 6);

        // Idle timeout clears buffer so partial input does not fire later.
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('s'), 10_000)
                .is_none()
        );
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('i'), 10_050)
                .is_none()
        );
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('g'), 10_100)
                .is_none()
        );
        // 6 seconds later (> 5000ms idle timeout): buffer cleared before delimiter.
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char(' '), 16_200)
                .is_none()
        );

        // Explicit Reset (focus change / mouse click) clears buffer.
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('s'), 20_000)
                .is_none()
        );
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('i'), 20_010)
                .is_none()
        );
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char('g'), 20_020)
                .is_none()
        );
        assert!(matcher.push_key(KeystrokeEvent::Reset, 20_030).is_none());
        assert_eq!(matcher.buffer_len(), 0);
        assert!(
            matcher
                .push_key(KeystrokeEvent::Char(' '), 20_040)
                .is_none()
        );
    }

    #[test]
    fn saved_snippet_auto_expand_defaults_to_false_for_legacy_json() {
        let legacy_json = r#"{
            "id": "legacy-1",
            "title": "Old",
            "alias": "old",
            "content": "Hello",
            "pinned_to_home": false,
            "created_at": 1,
            "updated_at": 1
        }"#;
        let parsed: SavedSnippet = serde_json::from_str(legacy_json).unwrap();
        assert!(!parsed.auto_expand);

        let camel_json = r#"{
            "id": "camel-1",
            "title": "New",
            "alias": "new",
            "content": "Hi",
            "pinnedToHome": true,
            "autoExpand": true
        }"#;
        let parsed_camel: SavedSnippet = serde_json::from_str(camel_json).unwrap();
        assert!(parsed_camel.auto_expand);
        assert!(parsed_camel.pinned_to_home);
    }
}
