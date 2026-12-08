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

/// Returns `true` when `text` contains at least one supported template variable token.
pub fn contains_template_variables(text: &str) -> bool {
    if !text.contains("{{") {
        return false;
    }
    ["{{date}}", "{{time}}", "{{datetime}}", "{{clipboard}}"]
        .iter()
        .any(|token| text.contains(token))
}

/// Expands `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}` in a single
/// strictly non-recursive pass.
///
/// - Any variable syntax present inside `clipboard_text` is copied verbatim and never re-expanded.
/// - `{{clipboard}}` is capped at `16 KiB` on a UTF-8 scalar boundary (`INV-74`).
/// - Sequences like `{{{date}}}` emit `{` and expand `{{date}}`.
pub fn expand_template(template: &str, clipboard_text: Option<&str>, now: LocalDateTime) -> String {
    if !template.contains("{{") {
        return template.to_string();
    }

    let mut date_cache: Option<String> = None;
    let mut time_cache: Option<String> = None;
    let mut datetime_cache: Option<String> = None;
    let mut clipboard_cache: Option<&str> = None;

    let mut out = String::with_capacity(template.len());
    let mut idx = 0usize;
    let bytes = template.as_bytes();

    while idx < bytes.len() {
        let Some(rel) = template[idx..].find("{{") else {
            out.push_str(&template[idx..]);
            break;
        };
        out.push_str(&template[idx..idx + rel]);
        idx += rel;
        let rest = &template[idx..];

        if rest.starts_with("{{date}}") {
            let val = date_cache
                .get_or_insert_with(|| format!("{:04}-{:02}-{:02}", now.year, now.month, now.day));
            out.push_str(val);
            idx += "{{date}}".len();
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
            out.push('{');
            idx += 1;
        }
    }

    out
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
            existing.updated_at = now_secs;
            existing.clone()
        } else {
            let created = SavedSnippet {
                id: target_id,
                title: trimmed_title,
                alias: normalized_alias,
                content: bounded_content,
                pinned_to_home,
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
