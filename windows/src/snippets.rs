//! User text snippets library and strictly single-pass template expansion.

use crate::clipboard::current_unix_secs;
use crate::protocol::SnippetItemView;
use crate::security::{ensure_private_dir, write_private_atomic};
use anyhow::{Context, Result, bail};
use lumen_domain::snippets::{LocalDateTime, bounded_non_empty_text};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use lumen_domain::snippets::{
    ExpandedTemplate, MAX_SNIPPET_CONTENT_BYTES, MAX_TEMPLATE_CLIPBOARD_BYTES, RESERVED_VERBS,
    TriggerRule, contains_template_variables, normalize_alias,
};

static SNIPPET_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Expands `{{date}}`, `{{time}}`, `{{datetime}}`, and `{{clipboard}}` in a single
/// strictly non-recursive pass using `(year, month, day, hour, minute)`.
///
/// Delegates directly to [`lumen_domain::snippets::expand_template`].
pub fn expand_template(
    template: &str,
    clipboard_text: Option<&str>,
    now_local: (i32, u32, u32, u32, u32),
) -> String {
    let (year, month, day, hour, minute) = now_local;
    lumen_domain::snippets::expand_template(
        template,
        clipboard_text,
        LocalDateTime {
            year,
            month,
            day,
            hour,
            minute,
        },
    )
}

/// Expands template tokens and returns expanded text plus left-arrow caret offset for
/// `{{cursor}}` / `$|$`.
pub fn expand_template_with_cursor(
    template: &str,
    clipboard_text: Option<&str>,
    now_local: (i32, u32, u32, u32, u32),
) -> ExpandedTemplate {
    let (year, month, day, hour, minute) = now_local;
    lumen_domain::snippets::expand_template_with_cursor(
        template,
        clipboard_text,
        LocalDateTime {
            year,
            month,
            day,
            hour,
            minute,
        },
    )
}

/// Expands `template` using the current OS local wall-clock time.
pub fn expand_template_now(template: &str, clipboard_text: Option<&str>) -> String {
    expand_template(template, clipboard_text, current_local_ymdh_m())
}

/// Expands `template` with cursor metadata using the current OS local wall-clock time.
pub fn expand_template_now_with_cursor(
    template: &str,
    clipboard_text: Option<&str>,
) -> ExpandedTemplate {
    expand_template_with_cursor(template, clipboard_text, current_local_ymdh_m())
}

#[cfg(windows)]
fn current_local_ymdh_m() -> (i32, u32, u32, u32, u32) {
    use windows::Win32::Foundation::SYSTEMTIME;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(lp_system_time: *mut SYSTEMTIME);
    }

    let mut st = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut st) };
    (
        i32::from(st.wYear),
        u32::from(st.wMonth),
        u32::from(st.wDay),
        u32::from(st.wHour),
        u32::from(st.wMinute),
    )
}

#[cfg(all(unix, target_pointer_width = "64"))]
fn current_local_ymdh_m() -> (i32, u32, u32, u32, u32) {
    use core::ffi::{c_char, c_int, c_long};

    #[repr(C)]
    struct PosixTm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
        _pad: [usize; 4],
    }

    unsafe extern "C" {
        fn time(tloc: *mut c_long) -> c_long;
        fn localtime_r(timep: *const c_long, result: *mut PosixTm) -> *mut PosixTm;
    }

    let now_secs = unsafe { time(core::ptr::null_mut()) };
    let mut tm = core::mem::MaybeUninit::<PosixTm>::zeroed();
    let ptr = unsafe { localtime_r(&now_secs, tm.as_mut_ptr()) };
    if ptr.is_null() {
        return utc_ymdh_m_fallback();
    }
    let tm = unsafe { tm.assume_init() };
    (
        1900 + tm.tm_year,
        u32::try_from(tm.tm_mon + 1).unwrap_or(1),
        u32::try_from(tm.tm_mday).unwrap_or(1),
        u32::try_from(tm.tm_hour).unwrap_or(0),
        u32::try_from(tm.tm_min).unwrap_or(0),
    )
}

#[cfg(all(not(windows), not(all(unix, target_pointer_width = "64"))))]
fn current_local_ymdh_m() -> (i32, u32, u32, u32, u32) {
    utc_ymdh_m_fallback()
}

#[cfg(not(windows))]
fn utc_ymdh_m_fallback() -> (i32, u32, u32, u32, u32) {
    let secs = i64::try_from(current_unix_secs()).unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = u32::try_from(rem / 3_600).unwrap_or(0);
    let minute = u32::try_from((rem % 3_600) / 60).unwrap_or(0);

    // Howard Hinnant civil-from-days algorithm.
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
    (year, m, d, hour, minute)
}

/// A persisted user-authored reusable snippet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSnippet {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub alias: String,
    pub content: String,
    #[serde(default)]
    pub pinned_to_home: bool,
    #[serde(default, alias = "autoExpand")]
    pub auto_expand: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub last_used_at: Option<u64>,
}

impl SavedSnippet {
    /// Returns the explicit title if non-empty, otherwise the first non-empty line
    /// of content, falling back to `alias`.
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

    /// Converts this snippet into the UI-facing protocol view.
    pub fn to_view(&self) -> SnippetItemView {
        SnippetItemView {
            id: self.id.clone(),
            title: self.title.clone(),
            alias: self.alias.clone(),
            content: self.content.clone(),
            pinned_to_home: self.pinned_to_home,
            auto_expand: self.auto_expand,
            updated_at: self.updated_at,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum SnippetFile {
    Envelope {
        #[serde(default)]
        snippets: Vec<SavedSnippet>,
    },
    List(Vec<SavedSnippet>),
}

/// Persistent snippet template library stored independently from clipboard history
/// at `%LOCALAPPDATA%\Lumen\Snippets\snippets.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnippetLibrary {
    path: PathBuf,
    snippets: Vec<SavedSnippet>,
}

impl SnippetLibrary {
    /// Returns the default `snippets.json` path (portable or per-user).
    pub fn default_path() -> PathBuf {
        crate::paths::lumen_data_dir()
            .join("Snippets")
            .join("snippets.json")
    }

    /// Loads saved snippets from `path`, returning an empty library if absent.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let parsed: SnippetFile = serde_json::from_str(&raw)
                    .with_context(|| format!("failed to parse snippets at {}", path.display()))?;
                let snippets = match parsed {
                    SnippetFile::Envelope { snippets } | SnippetFile::List(snippets) => snippets,
                };
                Ok(Self { path, snippets })
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                path,
                snippets: Vec::new(),
            }),
            Err(err) => {
                Err(err).with_context(|| format!("failed to read snippets at {}", path.display()))
            }
        }
    }

    /// Returns the backing file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Persists the current library privately and atomically.
    pub fn save(&self) -> Result<()> {
        Self::save_snippets_to(&self.path, &self.snippets)
    }

    fn save_snippets_to(path: &Path, snippets: &[SavedSnippet]) -> Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            ensure_private_dir(parent)?;
        }
        let envelope = serde_json::json!({
            "snippets": snippets,
        });
        let mut payload = serde_json::to_vec_pretty(&envelope)?;
        payload.push(b'\n');
        write_private_atomic(path, &payload)
    }

    /// Creates or updates a snippet, enforcing alias format, reserved-verb exclusion,
    /// alias uniqueness, and atomic private persistence.
    pub fn upsert(
        &mut self,
        id: Option<&str>,
        title: &str,
        alias: &str,
        content: &str,
        pinned_to_home: bool,
    ) -> Result<SnippetItemView> {
        let existing_auto_expand = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|target| self.snippets.iter().find(|s| s.id == target))
            .map(|s| s.auto_expand)
            .unwrap_or(false);
        self.upsert_with_auto_expand(
            id,
            title,
            alias,
            content,
            pinned_to_home,
            existing_auto_expand,
        )
    }

    /// Creates or updates a snippet with an explicit `auto_expand` flag.
    pub fn upsert_with_auto_expand(
        &mut self,
        id: Option<&str>,
        title: &str,
        alias: &str,
        content: &str,
        pinned_to_home: bool,
        auto_expand: bool,
    ) -> Result<SnippetItemView> {
        let bounded_content = bounded_non_empty_text(content, MAX_SNIPPET_CONTENT_BYTES)
            .context("snippet content cannot be empty")?;

        let normalized_alias = normalize_alias(alias).context(
            "snippet alias must be 1..=32 non-whitespace characters without control chars",
        )?;
        if RESERVED_VERBS.contains(&normalized_alias.as_str()) {
            bail!("snippet alias '{normalized_alias}' is a reserved command verb");
        }

        let clean_id = id.map(str::trim).filter(|s| !s.is_empty());
        let target_id = clean_id.map(str::to_string).unwrap_or_else(|| {
            let seq = SNIPPET_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
            format!("snip-{}-{seq}", current_unix_secs())
        });

        if self
            .snippets
            .iter()
            .any(|s| s.alias == normalized_alias && s.id != target_id)
        {
            bail!("snippet alias '{normalized_alias}' is already in use");
        }

        let now = current_unix_secs();
        let trimmed_title = title.trim().to_string();

        let mut next = self.snippets.clone();
        let saved = if let Some(idx) = next.iter().position(|s| s.id == target_id) {
            let existing = &mut next[idx];
            existing.title = trimmed_title;
            existing.alias = normalized_alias;
            existing.content = bounded_content;
            existing.pinned_to_home = pinned_to_home;
            existing.auto_expand = auto_expand;
            existing.updated_at = now;
            existing.clone()
        } else {
            let created = SavedSnippet {
                id: target_id,
                title: trimmed_title,
                alias: normalized_alias,
                content: bounded_content,
                pinned_to_home,
                auto_expand,
                created_at: now,
                updated_at: now,
                last_used_at: None,
            };
            next.insert(0, created.clone());
            created
        };

        Self::save_snippets_to(&self.path, &next)?;
        self.snippets = next;
        Ok(saved.to_view())
    }

    /// Deletes the snippet matching `id` and persists the updated library atomically.
    pub fn delete(&mut self, id: &str) -> Result<bool> {
        if !self.snippets.iter().any(|s| s.id == id) {
            return Ok(false);
        }
        let mut next = self.snippets.clone();
        next.retain(|s| s.id != id);
        Self::save_snippets_to(&self.path, &next)?;
        self.snippets = next;
        Ok(true)
    }

    /// Toggles `pinned_to_home` on `id` and persists the change atomically.
    pub fn toggle_pin(&mut self, id: &str) -> Result<Option<bool>> {
        let Some(idx) = self.snippets.iter().position(|s| s.id == id) else {
            return Ok(None);
        };
        let mut next = self.snippets.clone();
        next[idx].pinned_to_home = !next[idx].pinned_to_home;
        next[idx].updated_at = current_unix_secs();
        let new_state = next[idx].pinned_to_home;
        Self::save_snippets_to(&self.path, &next)?;
        self.snippets = next;
        Ok(Some(new_state))
    }

    /// Toggles `auto_expand` on `id` and persists the change atomically.
    pub fn toggle_auto_expand(&mut self, id: &str) -> Result<Option<bool>> {
        let Some(idx) = self.snippets.iter().position(|s| s.id == id) else {
            return Ok(None);
        };
        let mut next = self.snippets.clone();
        next[idx].auto_expand = !next[idx].auto_expand;
        next[idx].updated_at = current_unix_secs();
        let new_state = next[idx].auto_expand;
        Self::save_snippets_to(&self.path, &next)?;
        self.snippets = next;
        Ok(Some(new_state))
    }

    /// Returns trigger rules for all snippets that have `auto_expand == true`.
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

    /// Records `last_used_at` for `id` and persists best-effort without throwing on
    /// caller activation paths.
    pub fn note_used(&mut self, id: &str) -> bool {
        let Some(idx) = self.snippets.iter().position(|s| s.id == id) else {
            return false;
        };
        self.snippets[idx].last_used_at = Some(current_unix_secs());
        let _ = self.save();
        true
    }

    /// Returns all saved snippets mapped to UI views.
    pub fn all_views(&self) -> Vec<SnippetItemView> {
        self.snippets.iter().map(SavedSnippet::to_view).collect()
    }

    /// Returns snippets pinned to home, ordered by most recently used/updated first.
    pub fn pinned_views(&self) -> Vec<SnippetItemView> {
        let mut pinned: Vec<&SavedSnippet> =
            self.snippets.iter().filter(|s| s.pinned_to_home).collect();
        pinned.sort_by(|lhs, rhs| {
            let lhs_ts = lhs.last_used_at.unwrap_or(lhs.updated_at);
            let rhs_ts = rhs.last_used_at.unwrap_or(rhs.updated_at);
            rhs_ts.cmp(&lhs_ts).then_with(|| lhs.id.cmp(&rhs.id))
        });
        pinned.into_iter().map(SavedSnippet::to_view).collect()
    }

    /// Searches snippets by `query`, prioritizing exact alias (108), alias prefix (84),
    /// then alias/title substring matches (62), ordered by score then recency.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SnippetItemView> {
        let term = query.trim().to_lowercase();
        if term.is_empty() || limit == 0 {
            return Vec::new();
        }
        let term_chars = term.chars().count();

        let mut scored: Vec<(i32, &SavedSnippet)> = self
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
                Some((score, snippet))
            })
            .collect();

        scored.sort_by(|(lhs_score, lhs), (rhs_score, rhs)| {
            rhs_score.cmp(lhs_score).then_with(|| {
                let lhs_ts = lhs.last_used_at.unwrap_or(lhs.updated_at);
                let rhs_ts = rhs.last_used_at.unwrap_or(rhs.updated_at);
                rhs_ts
                    .cmp(&lhs_ts)
                    .then_with(|| lhs.alias.cmp(&rhs.alias))
                    .then_with(|| lhs.id.cmp(&rhs.id))
            })
        });

        scored
            .into_iter()
            .take(limit)
            .map(|(_, s)| s.to_view())
            .collect()
    }

    /// Returns the stored snippet matching `id`, if present.
    pub fn get(&self, id: &str) -> Option<&SavedSnippet> {
        self.snippets.iter().find(|s| s.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "lumen-win-snip-{label}-{}-{nanos}",
                std::process::id()
            ))
            .join("Snippets")
            .join("snippets.json")
    }

    #[test]
    fn expand_template_is_strictly_single_pass_and_non_recursive() {
        let now = (2026, 12, 2, 9, 5);
        let tpl = "Date={{date}} Time={{time}} Full={{datetime}} Body={{clipboard}}";
        let clip = "nested {{date}} and {{clipboard}} and {{time}}";
        let out = expand_template(tpl, Some(clip), now);
        assert_eq!(
            out,
            "Date=2026-12-02 Time=09:05 Full=2026-12-02 09:05 Body=nested {{date}} and {{clipboard}} and {{time}}"
        );

        // Brace edge case matching Swift expander: "{{{date}}}" -> "{2026-12-02}".
        assert_eq!(expand_template("{{{date}}}", None, now), "{2026-12-02}");
        // Unknown tokens are preserved verbatim.
        assert_eq!(
            expand_template("Keep {{unknown}} intact", None, now),
            "Keep {{unknown}} intact"
        );

        // Local wall-clock convenience wrapper produces non-empty date formatting.
        let live = expand_template_now("{{date}}", None);
        assert_eq!(live.len(), 10);
        assert_eq!(&live[4..5], "-");
        assert_eq!(&live[7..8], "-");
    }

    #[test]
    fn expand_template_caps_clipboard_at_16kib_cjk_char_boundary() {
        let cjk = "测".repeat(6000); // 18,000 bytes (> 16 KiB)
        let out = expand_template("{{clipboard}}", Some(&cjk), (2026, 1, 1, 0, 0));
        assert!(out.len() <= MAX_TEMPLATE_CLIPBOARD_BYTES);
        assert_eq!(out.len() % 3, 0);
        assert_eq!(out.len(), (MAX_TEMPLATE_CLIPBOARD_BYTES / 3) * 3);
        assert!(out.chars().all(|c| c == '测'));
    }

    #[test]
    fn snippet_library_alias_lookup_priority_and_reserved_verbs() {
        let path = unique_temp_path("search-priority");
        let mut lib = SnippetLibrary::load(&path).unwrap();

        lib.upsert(None, "Daily Standup", "dayreport", "Done/Next", false)
            .unwrap();
        lib.upsert(None, "Day Prefix", "day", "Exact day", false)
            .unwrap();
        lib.upsert(None, "Contains day in title", "meeting", "Notes", false)
            .unwrap();

        let hits = lib.search("day", 10);
        assert_eq!(hits.len(), 3);
        // Exact alias ("day", score 108) > alias prefix ("dayreport", score 84) > title match ("meeting", score 62).
        assert_eq!(hits[0].alias, "day");
        assert_eq!(hits[1].alias, "dayreport");
        assert_eq!(hits[2].alias, "meeting");

        // Reserved command verbs and duplicate aliases are rejected.
        assert!(lib.upsert(None, "Bad", "tr", "hello", false).is_err());
        assert!(lib.upsert(None, "Bad", "qa", "hello", false).is_err());
        assert!(lib.upsert(None, "Dup", "DAY", "other", false).is_err());

        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn snippet_library_private_atomic_save_reload_pin_delete() {
        let path = unique_temp_path("roundtrip");
        let mut lib = SnippetLibrary::load(&path).unwrap();
        assert!(lib.all_views().is_empty());

        let created = lib
            .upsert(None, "Invoice Info", "!fapiao", "Tax ID: 12345", true)
            .unwrap();
        let secondary = lib
            .upsert(None, "Greeting", "!hi", "Hello {{clipboard}}", false)
            .unwrap();

        assert_eq!(lib.pinned_views().len(), 1);
        assert_eq!(lib.pinned_views()[0].id, created.id);
        assert!(lib.note_used(&created.id));

        let reloaded = SnippetLibrary::load(&path).unwrap();
        assert_eq!(reloaded.all_views().len(), 2);
        let stored = reloaded.get(&created.id).unwrap();
        assert_eq!(stored.alias, "!fapiao");
        assert_eq!(stored.title, "Invoice Info");
        assert!(stored.last_used_at.is_some());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }

        let mut mutable = reloaded;
        assert_eq!(mutable.toggle_pin(&secondary.id).unwrap(), Some(true));
        assert_eq!(mutable.pinned_views().len(), 2);
        assert!(mutable.delete(&created.id).unwrap());
        assert!(!mutable.delete(&created.id).unwrap());

        let final_reload = SnippetLibrary::load(&path).unwrap();
        assert_eq!(final_reload.all_views().len(), 1);
        assert_eq!(final_reload.all_views()[0].id, secondary.id);

        let _ = fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }
}
