//! Persistent clipboard history monitor, freshness tracker, and JSON history store.

use crate::protocol::ClipboardItemView;
use crate::security::write_private_atomic;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Duration during which a newly copied non-sensitive clipboard text remains eligible
/// for automatic launcher context fallback.
pub const FRESH_WINDOW: Duration = Duration::from_secs(60);

/// Default retained clipboard history item cap.
pub const DEFAULT_LIMIT: usize = 200;

/// Minimum allowed retained clipboard history item cap.
pub const MIN_LIMIT: usize = 20;

/// Maximum allowed retained clipboard history item cap.
pub const MAX_LIMIT: usize = 1000;

/// Maximum UTF-8 byte length stored per clipboard history text item (64 KiB).
pub const MAX_ITEM_TEXT_BYTES: usize = 64 * 1024;

static ITEM_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

// Tracks the most recent clipboard sequence number written internally by Lumen
// (`seq + 1` encoded, `0` = none) so `ClipboardTracker` never loops on self-writes.
static LAST_SELF_WRITE_SEQ_PLUS_ONE: AtomicU64 = AtomicU64::new(0);

/// Records an internal clipboard write sequence number in the process-wide guard.
pub fn record_internal_clipboard_seq(seq: u32) {
    LAST_SELF_WRITE_SEQ_PLUS_ONE.store(u64::from(seq) + 1, Ordering::Release);
}

/// Returns the most recent clipboard sequence number written internally by Lumen, if any.
pub fn last_internal_clipboard_seq() -> Option<u32> {
    let raw = LAST_SELF_WRITE_SEQ_PLUS_ONE.load(Ordering::Acquire);
    raw.checked_sub(1).and_then(|v| u32::try_from(v).ok())
}

/// Truncates `text` to at most `max_bytes` along a valid UTF-8 character boundary.
pub(crate) fn truncate_utf8_boundary(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Returns a bounded, whitespace-non-empty owned copy of `text`.
pub(crate) fn bounded_non_empty_text(text: &str, max_bytes: usize) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let bounded = truncate_utf8_boundary(text, max_bytes);
    if bounded.trim().is_empty() {
        None
    } else {
        Some(bounded.to_string())
    }
}

/// Collapses internal whitespace into single spaces and caps preview length cleanly.
pub(crate) fn collapse_preview(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;
    for word in text.split_whitespace() {
        if !out.is_empty() {
            if count + 1 > max_chars {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars() {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

/// Returns the per-user Lumen application data root (`%LOCALAPPDATA%\Lumen` on Windows,
/// `$HOME/.lumen` on non-Windows).
pub(crate) fn default_lumen_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            return dir.join("Lumen");
        }
        if let Some(profile) = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            return profile.join("AppData").join("Local").join("Lumen");
        }
    }
    let base = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join(".lumen")
}

/// Returns the current Unix epoch timestamp in seconds.
pub(crate) fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Tracks clipboard sequence freshness, sensitive content suppression, self-writes,
/// and anti-resurrection consumption state.
#[derive(Clone, Debug, Default)]
pub struct ClipboardTracker {
    last_seq: u32,
    has_baseline: bool,
    last_changed_at: Option<Instant>,
    self_written_seq: Option<u32>,
    suppressed_seq: Option<u32>,
    last_changed_sensitive: bool,
}

impl ClipboardTracker {
    /// Creates a tracker primed with `initial_seq` so pre-existing clipboard contents
    /// are treated as stale until a subsequent sequence change occurs.
    pub fn new(initial_seq: u32) -> Self {
        Self {
            last_seq: initial_seq,
            has_baseline: true,
            last_changed_at: None,
            self_written_seq: None,
            suppressed_seq: None,
            last_changed_sensitive: false,
        }
    }

    /// Returns the most recently observed clipboard sequence number.
    pub fn last_seq(&self) -> u32 {
        self.last_seq
    }

    /// Records a system clipboard observation at `now`.
    ///
    /// Ignores changes matching `self_written_seq`, avoids refreshing timers when `seq`
    /// has not changed since the last observation, and clears prior suppression only
    /// when a new `seq` arrives.
    pub fn record_system_change(&mut self, seq: u32, sensitive: bool, now: Instant) {
        if self.self_written_seq == Some(seq) {
            self.last_seq = seq;
            self.has_baseline = true;
            self.last_changed_at = None;
            self.last_changed_sensitive = false;
            return;
        }

        if self.has_baseline && seq == self.last_seq {
            return;
        }

        if seq != self.last_seq {
            self.suppressed_seq = None;
            self.self_written_seq = None;
        }
        self.last_seq = seq;
        self.has_baseline = true;
        self.last_changed_at = Some(now);
        self.last_changed_sensitive = sensitive;
    }

    /// Marks `seq` as written internally by Lumen so it is excluded from fresh context
    /// capture and history re-ingestion.
    pub fn mark_self_write(&mut self, seq: u32) {
        self.self_written_seq = Some(seq);
        self.last_seq = seq;
        self.has_baseline = true;
        self.last_changed_at = None;
        self.last_changed_sensitive = false;
    }

    /// Suppresses the current `last_seq` until a different clipboard sequence arrives
    /// (anti-resurrection after consume or strip).
    pub fn mark_consumed_or_stripped(&mut self) {
        self.suppressed_seq = Some(self.last_seq);
        self.last_changed_at = None;
    }

    /// Reads clipboard text via `read_text` ONLY when enabled, non-sensitive,
    /// not self-written, not suppressed, and within [`FRESH_WINDOW`].
    pub fn fresh_text(
        &self,
        enabled: bool,
        now: Instant,
        read_text: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        if !enabled || self.last_changed_sensitive {
            return None;
        }
        if self.suppressed_seq == Some(self.last_seq)
            || self.self_written_seq == Some(self.last_seq)
        {
            return None;
        }
        let changed_at = self.last_changed_at?;
        let elapsed = now.checked_duration_since(changed_at)?;
        if elapsed > FRESH_WINDOW {
            return None;
        }
        read_text().and_then(|raw| bounded_non_empty_text(&raw, MAX_ITEM_TEXT_BYTES))
    }
}

/// Persisted clipboard history entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardHistoryItem {
    pub id: String,
    #[serde(default = "default_text_kind")]
    pub kind: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub file_path: Option<String>,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default, alias = "captured_at")]
    pub captured_at_ms: u64,
}

fn default_text_kind() -> String {
    "text".to_string()
}

impl ClipboardHistoryItem {
    /// Converts this stored entry to its UI-facing view model.
    pub fn to_view(&self) -> ClipboardItemView {
        let preview = if let Some(text) = &self.text {
            collapse_preview(text, 120)
        } else if let Some(path) = &self.file_path {
            Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(path)
                .to_string()
        } else {
            String::new()
        };

        ClipboardItemView {
            id: self.id.clone(),
            kind: self.kind.clone(),
            preview,
            text: self.text.clone(),
            file_path: self.file_path.clone(),
            source_app: self.source_app.clone(),
            pinned: self.pinned,
            alias: self.alias.clone(),
            captured_at: self.captured_at_ms,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum ClipboardHistoryFile {
    Envelope { items: Vec<ClipboardHistoryItem> },
    List(Vec<ClipboardHistoryItem>),
}

/// Persistent JSON-backed clipboard history store (`%LOCALAPPDATA%\Lumen\clipboard-history.json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardHistoryStore {
    path: PathBuf,
    pub items: Vec<ClipboardHistoryItem>,
    pub max_items: usize,
}

impl ClipboardHistoryStore {
    /// Returns the default per-user `clipboard-history.json` path.
    pub fn default_path() -> PathBuf {
        default_lumen_data_dir().join("clipboard-history.json")
    }

    /// Clamps `limit` to the supported `20..=1000` retention range.
    pub fn clamp_limit(limit: usize) -> usize {
        limit.clamp(MIN_LIMIT, MAX_LIMIT)
    }

    /// Loads clipboard history from `path`, returning an empty store when absent.
    pub fn load(path: impl AsRef<Path>, limit: usize) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let max_items = Self::clamp_limit(limit);
        match fs::read_to_string(&path) {
            Ok(raw) => {
                let parsed: ClipboardHistoryFile =
                    serde_json::from_str(&raw).with_context(|| {
                        format!("failed to parse clipboard history at {}", path.display())
                    })?;
                let items = match parsed {
                    ClipboardHistoryFile::Envelope { items }
                    | ClipboardHistoryFile::List(items) => items,
                };
                let mut store = Self {
                    path,
                    items,
                    max_items,
                };
                store.prune_unpinned_to_limit();
                Ok(store)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                path,
                items: Vec::new(),
                max_items,
            }),
            Err(err) => Err(err)
                .with_context(|| format!("failed to read clipboard history at {}", path.display())),
        }
    }

    /// Returns the backing file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Atomically persists clipboard history using [`write_private_atomic`].
    pub fn save(&self) -> Result<()> {
        let envelope = serde_json::json!({
            "items": &self.items,
        });
        let mut payload = serde_json::to_vec_pretty(&envelope)?;
        payload.push(b'\n');
        write_private_atomic(&self.path, &payload)
    }

    /// Updates retention limit (clamped `20..=1000`) and prunes oldest unpinned entries.
    pub fn set_limit(&mut self, limit: usize) {
        self.max_items = Self::clamp_limit(limit);
        self.prune_unpinned_to_limit();
    }

    /// Records copied plain text (up to 64 KiB), deduplicating identical text to the front
    /// while preserving its `pinned` flag and evicting oldest unpinned items past `max_items`.
    pub fn record_text(&mut self, text: &str, now_ms: u64) -> Option<ClipboardHistoryItem> {
        self.record_text_with_source(text, now_ms, None)
    }

    /// Variant of [`Self::record_text`] that also attaches an optional source application name.
    pub fn record_text_with_source(
        &mut self,
        text: &str,
        now_ms: u64,
        source_app: Option<String>,
    ) -> Option<ClipboardHistoryItem> {
        let bounded = bounded_non_empty_text(text, MAX_ITEM_TEXT_BYTES)?;

        if let Some(existing_idx) = self
            .items
            .iter()
            .position(|item| item.text.as_deref() == Some(bounded.as_str()))
        {
            let mut item = self.items.remove(existing_idx);
            item.captured_at_ms = now_ms;
            if source_app.is_some() {
                item.source_app = source_app;
            }
            self.items.insert(0, item.clone());
            return Some(item);
        }

        // Preserve pinned entries strictly: if all slots are pinned, skip new unpinned insert.
        let pinned_count = self.items.iter().filter(|item| item.pinned).count();
        if pinned_count >= self.max_items {
            return None;
        }

        let seq = ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let item = ClipboardHistoryItem {
            id: format!("clip-{now_ms}-{seq}"),
            kind: "text".to_string(),
            text: Some(bounded),
            file_path: None,
            source_app,
            pinned: false,
            alias: None,
            captured_at_ms: now_ms,
        };
        self.items.insert(0, item.clone());
        self.prune_unpinned_to_limit();
        Some(item)
    }

    /// Toggles `pinned` on the entry matching `id`, returning the new state if found.
    pub fn toggle_pin(&mut self, id: &str) -> Option<bool> {
        let item = self.items.iter_mut().find(|item| item.id == id)?;
        item.pinned = !item.pinned;
        Some(item.pinned)
    }

    /// Deletes the entry matching `id`, returning `true` when an entry was removed.
    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() < before
    }

    /// Removes all unpinned entries while keeping pinned entries intact.
    pub fn clear_unpinned(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|item| item.pinned);
        before - self.items.len()
    }

    /// Removes all entries including pinned entries.
    pub fn clear_all(&mut self) -> usize {
        let count = self.items.len();
        self.items.clear();
        count
    }

    /// Searches stored history items case-insensitively across text, alias, source app,
    /// and file path, ranking substring hits before fuzzy matches while preserving recency.
    pub fn search(&self, query: &str, limit: usize) -> Vec<ClipboardItemView> {
        if limit == 0 {
            return Vec::new();
        }
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return self
                .items
                .iter()
                .take(limit)
                .map(ClipboardHistoryItem::to_view)
                .collect();
        }

        let mut substring_hits = Vec::new();
        let mut fuzzy_hits = Vec::new();
        for item in &self.items {
            let fields = [
                item.text.as_deref(),
                item.alias.as_deref(),
                item.source_app.as_deref(),
                item.file_path.as_deref(),
            ];
            let mut is_substring = false;
            let mut is_fuzzy = false;
            for field in fields.into_iter().flatten() {
                let lower = field.to_lowercase();
                if lower.contains(&needle) {
                    is_substring = true;
                    break;
                }
                if !is_fuzzy && is_subsequence(&needle, &lower) {
                    is_fuzzy = true;
                }
            }
            if is_substring {
                substring_hits.push(item.to_view());
                if substring_hits.len() >= limit {
                    break;
                }
            } else if is_fuzzy {
                fuzzy_hits.push(item.to_view());
            }
        }

        if substring_hits.len() >= limit {
            substring_hits.truncate(limit);
            return substring_hits;
        }
        let remaining = limit - substring_hits.len();
        substring_hits.extend(fuzzy_hits.into_iter().take(remaining));
        substring_hits
    }

    /// Returns stored text for `id`, if present.
    pub fn get_text(&self, id: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|item| item.id == id)
            .and_then(|item| item.text.as_deref())
    }

    fn prune_unpinned_to_limit(&mut self) {
        while self.items.len() > self.max_items {
            if let Some(oldest_unpinned) = self.items.iter().rposition(|item| !item.pinned) {
                self.items.remove(oldest_unpinned);
            } else {
                break;
            }
        }
    }
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut n_chars = needle.chars();
    let Some(mut target) = n_chars.next() else {
        return true;
    };
    for ch in haystack.chars() {
        if ch == target {
            if let Some(next) = n_chars.next() {
                target = next;
            } else {
                return true;
            }
        }
    }
    false
}

#[cfg(windows)]
mod win32 {
    use super::record_internal_clipboard_seq;
    use anyhow::{Context, Result, bail};
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    use windows_core::PCWSTR;

    const MAX_READ_UTF16_UNITS: usize = 1024 * 1024;

    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    struct GlobalLockGuard(HGLOBAL);

    impl Drop for GlobalLockGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = GlobalUnlock(self.0);
            }
        }
    }

    fn to_wide_null(raw: &str) -> Vec<u16> {
        OsStr::new(raw)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn register_format(name: &str) -> u32 {
        let wide = to_wide_null(name);
        unsafe { RegisterClipboardFormatW(PCWSTR::from_raw(wide.as_ptr())) }
    }

    fn is_format_available(fmt: u32) -> bool {
        fmt != 0 && unsafe { IsClipboardFormatAvailable(fmt) }.is_ok()
    }

    fn is_sensitive_while_clipboard_open() -> bool {
        let exclude = register_format("ExcludeClipboardContentFromMonitorProcessing");
        if is_format_available(exclude) {
            return true;
        }
        let viewer_ignore = register_format("Clipboard Viewer Ignore");
        if is_format_available(viewer_ignore) {
            return true;
        }
        let can_history = register_format("CanIncludeInClipboardHistory");
        if is_format_available(can_history) {
            let Ok(handle) = (unsafe { GetClipboardData(can_history) }) else {
                // Format is present but unreadable: fail closed so concealed secrets never leak.
                return true;
            };
            let hmem = HGLOBAL(handle.0);
            let size = unsafe { GlobalSize(hmem) };
            if size < std::mem::size_of::<u32>() {
                return true;
            }
            let ptr = unsafe { GlobalLock(hmem) };
            if ptr.is_null() {
                return true;
            }
            let _lock_guard = GlobalLockGuard(hmem);
            let allowed = unsafe { std::ptr::read_unaligned(ptr.cast::<u32>()) };
            if allowed == 0 {
                return true;
            }
        }
        false
    }

    /// Returns `true` when the Windows clipboard carries any sensitive/concealed format marker.
    pub fn is_current_clipboard_sensitive() -> bool {
        let exclude = register_format("ExcludeClipboardContentFromMonitorProcessing");
        if is_format_available(exclude) {
            return true;
        }
        let viewer_ignore = register_format("Clipboard Viewer Ignore");
        if is_format_available(viewer_ignore) {
            return true;
        }
        let can_history = register_format("CanIncludeInClipboardHistory");
        if !is_format_available(can_history) {
            return false;
        }
        if unsafe { OpenClipboard(None) }.is_err() {
            return true;
        }
        let _guard = ClipboardGuard;
        is_sensitive_while_clipboard_open()
    }

    /// Reads `CF_UNICODETEXT` from the Windows clipboard only if it carries no sensitive markers.
    pub fn read_clipboard_text_if_safe() -> Option<String> {
        let seq_before = unsafe { GetClipboardSequenceNumber() };
        if unsafe { OpenClipboard(None) }.is_err() {
            return None;
        }
        let _guard = ClipboardGuard;

        if is_sensitive_while_clipboard_open() {
            return None;
        }
        let cf_unicode = u32::from(CF_UNICODETEXT.0);
        if unsafe { IsClipboardFormatAvailable(cf_unicode) }.is_err() {
            return None;
        }
        let handle = unsafe { GetClipboardData(cf_unicode) }.ok()?;
        let hmem = HGLOBAL(handle.0);
        let size_bytes = unsafe { GlobalSize(hmem) };
        if size_bytes < std::mem::size_of::<u16>() {
            return None;
        }
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            return None;
        }
        let _lock_guard = GlobalLockGuard(hmem);
        let max_units = (size_bytes / std::mem::size_of::<u16>()).min(MAX_READ_UTF16_UNITS);
        let mut units = Vec::with_capacity(max_units.min(4096));
        for idx in 0..max_units {
            let unit = unsafe { std::ptr::read_unaligned(ptr.cast::<u16>().add(idx)) };
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        drop(_lock_guard);
        drop(_guard);

        if unsafe { GetClipboardSequenceNumber() } != seq_before {
            return None;
        }
        let text = String::from_utf16_lossy(&units);
        (!text.is_empty()).then_some(text)
    }

    /// Writes `text` as `CF_UNICODETEXT` to the Windows clipboard and returns the new
    /// clipboard sequence number while marking it as an internal write.
    pub fn write_clipboard_text_with_seq(text: &str) -> Result<u32> {
        let wide = to_wide_null(text);
        let byte_len = wide
            .len()
            .checked_mul(std::mem::size_of::<u16>())
            .context("clipboard text too large")?;

        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, byte_len) }
            .context("GlobalAlloc failed for clipboard text")?;
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            bail!("GlobalLock failed for clipboard text");
        }
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
            let _ = GlobalUnlock(hmem);
        }

        if let Err(err) = unsafe { OpenClipboard(None) } {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("OpenClipboard failed");
        }
        let guard = ClipboardGuard;

        if let Err(err) = unsafe { EmptyClipboard() } {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("EmptyClipboard failed");
        }

        if let Err(err) =
            unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hmem.0))) }
        {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("SetClipboardData failed");
        }

        // OS owns `hmem` after SetClipboardData succeeds; close before reading sequence number.
        drop(guard);
        let seq = unsafe { GetClipboardSequenceNumber() };
        record_internal_clipboard_seq(seq);
        Ok(seq)
    }
}

#[cfg(windows)]
pub use win32::{
    is_current_clipboard_sensitive, read_clipboard_text_if_safe, write_clipboard_text_with_seq,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "lumen-win-clip-{label}-{}-{nanos}",
                std::process::id()
            ))
            .join("clipboard-history.json")
    }

    #[test]
    fn tracker_respects_59s_fresh_vs_61s_expired() {
        let t0 = Instant::now();
        let mut tracker = ClipboardTracker::default();
        tracker.record_system_change(10, false, t0);

        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(59), || Some(
                "fresh clip".to_string()
            )),
            Some("fresh clip".to_string())
        );

        let reader_called = Cell::new(false);
        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(61), || {
                reader_called.set(true);
                Some("expired clip".to_string())
            }),
            None
        );
        assert!(
            !reader_called.get(),
            "expired clipboard must not even invoke reader"
        );
    }

    #[test]
    fn tracker_suppresses_sensitive_clipboard_changes() {
        let t0 = Instant::now();
        let mut tracker = ClipboardTracker::default();
        tracker.record_system_change(21, true, t0);

        let reader_called = Cell::new(false);
        let res = tracker.fresh_text(true, t0 + Duration::from_secs(1), || {
            reader_called.set(true);
            Some("password-secret".to_string())
        });
        assert_eq!(res, None);
        assert!(!reader_called.get());
    }

    #[test]
    fn tracker_excludes_self_writes_until_subsequent_user_change() {
        let t0 = Instant::now();
        let mut tracker = ClipboardTracker::new(1);
        tracker.record_system_change(2, false, t0);
        assert_eq!(
            tracker.fresh_text(true, t0, || Some("user copy".to_string())),
            Some("user copy".to_string())
        );

        tracker.mark_self_write(3);
        tracker.record_system_change(3, false, t0 + Duration::from_secs(1));
        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(1), || Some(
                "lumen paste".to_string()
            )),
            None
        );

        tracker.record_system_change(4, false, t0 + Duration::from_secs(2));
        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(2), || Some(
                "next user copy".to_string()
            )),
            Some("next user copy".to_string())
        );
    }

    #[test]
    fn tracker_consume_anti_resurrection_stays_suppressed_until_new_seq() {
        let t0 = Instant::now();
        let mut tracker = ClipboardTracker::default();
        tracker.record_system_change(50, false, t0);
        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(1), || Some(
                "one-shot".to_string()
            )),
            Some("one-shot".to_string())
        );

        tracker.mark_consumed_or_stripped();
        // Repeated polls with the same sequence number must NOT resurrect it.
        tracker.record_system_change(50, false, t0 + Duration::from_secs(5));
        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(5), || Some(
                "one-shot".to_string()
            )),
            None
        );

        // Only a brand-new clipboard sequence number resets suppression.
        tracker.record_system_change(51, false, t0 + Duration::from_secs(6));
        assert_eq!(
            tracker.fresh_text(true, t0 + Duration::from_secs(6), || Some(
                "fresh-again".to_string()
            )),
            Some("fresh-again".to_string())
        );
    }

    #[test]
    fn history_store_preserves_pins_during_fifo_eviction_and_deduplicates() {
        let path = unique_temp_path("fifo-pins");
        let mut store = ClipboardHistoryStore::load(&path, 5).expect("load empty");
        // Limit must clamp to minimum 20.
        assert_eq!(store.max_items, MIN_LIMIT);

        let pinned_item = store.record_text("pinned-secret-note", 100).unwrap();
        assert_eq!(store.toggle_pin(&pinned_item.id), Some(true));

        for i in 1..=25 {
            store.record_text(&format!("entry-{i}"), 100 + i as u64);
        }

        assert_eq!(store.items.len(), MIN_LIMIT);
        assert!(
            store
                .items
                .iter()
                .any(|item| item.id == pinned_item.id && item.pinned),
            "pinned item must survive FIFO eviction"
        );
        // Oldest unpinned entries (`entry-1`..`entry-6`) should be evicted; `entry-7`..`entry-25` stay.
        assert!(
            store
                .search("entry-1", 10)
                .iter()
                .all(|v| v.text.as_deref() != Some("entry-1"))
        );
        assert!(
            store
                .search("entry-25", 5)
                .iter()
                .any(|v| v.text.as_deref() == Some("entry-25"))
        );

        // Deduplicating existing pinned item promotes it to index 0 while preserving `pinned`.
        let promoted = store.record_text("pinned-secret-note", 999).unwrap();
        assert_eq!(promoted.id, pinned_item.id);
        assert!(promoted.pinned);
        assert_eq!(store.items[0].id, pinned_item.id);
        assert_eq!(store.items.len(), MIN_LIMIT);
    }

    #[test]
    fn history_store_atomic_json_roundtrip_and_actions() {
        let path = unique_temp_path("roundtrip");
        let mut store = ClipboardHistoryStore::load(&path, 250).expect("initial load");
        assert_eq!(store.max_items, 250);

        let first = store.record_text("Hello world", 1000).unwrap();
        let second = store.record_text("Rust cargo test", 2000).unwrap();
        assert_eq!(store.toggle_pin(&first.id), Some(true));
        store.save().expect("save");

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

        let mut reloaded = ClipboardHistoryStore::load(&path, 250).expect("reload");
        assert_eq!(reloaded.items.len(), 2);
        assert_eq!(reloaded.get_text(&first.id), Some("Hello world"));
        assert_eq!(reloaded.get_text(&second.id), Some("Rust cargo test"));
        assert!(reloaded.search("cargo", 5).len() == 1);

        assert_eq!(reloaded.clear_unpinned(), 1);
        assert_eq!(reloaded.items.len(), 1);
        assert!(reloaded.items[0].pinned);

        assert!(reloaded.delete(&first.id));
        assert!(reloaded.items.is_empty());

        let third = reloaded.record_text("temp", 3000).unwrap();
        assert_eq!(reloaded.get_text(&third.id), Some("temp"));
        assert_eq!(reloaded.clear_all(), 1);
        assert!(reloaded.items.is_empty());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn history_store_caps_item_text_at_64kib_utf8_boundary() {
        let path = unique_temp_path("cap64k");
        let mut store = ClipboardHistoryStore::load(&path, 200).unwrap();
        let oversized = "中".repeat(30_000); // 90,000 bytes (> 64 KiB)
        let item = store.record_text(&oversized, 5000).unwrap();
        let stored = item.text.as_deref().unwrap();
        assert!(stored.len() <= MAX_ITEM_TEXT_BYTES);
        assert!(stored.len() > MAX_ITEM_TEXT_BYTES - 4);
    }

    #[test]
    fn history_store_set_limit_and_internal_seq_guard() {
        let path = unique_temp_path("limit-shrink");
        let mut store = ClipboardHistoryStore::load(&path, 30).unwrap();
        let pinned = store.record_text("keep-me", 10).unwrap();
        assert_eq!(store.toggle_pin(&pinned.id), Some(true));
        for i in 0..25 {
            store.record_text(&format!("item-{i}"), 20 + i);
        }
        assert_eq!(store.items.len(), 26);

        store.set_limit(20);
        assert_eq!(store.max_items, 20);
        assert_eq!(store.items.len(), 20);
        assert!(store.items.iter().any(|i| i.id == pinned.id));

        record_internal_clipboard_seq(777);
        assert_eq!(last_internal_clipboard_seq(), Some(777));

        let t0 = Instant::now();
        let mut tracker = ClipboardTracker::default();
        tracker.record_system_change(88, false, t0);
        assert_eq!(
            tracker.fresh_text(false, t0, || Some("ignored".into())),
            None
        );
    }
}
