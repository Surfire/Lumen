//! Persistent clipboard history monitor, freshness tracker, and JSON history store.

use crate::gemma_runtime::Sha256;
use crate::protocol::ClipboardItemView;
use crate::security::write_private_atomic;
use anyhow::{Context, Result};
use lumen::clipboard_index::LiveClipRef;
use lumen_domain::SearchSort;
use lumen_domain::clipboard_policy::is_sensitive_expiring_text;
use lumen_domain::clipboard_search::{
    ClipboardItemKind, ClipboardKindFilter, ClipboardLexicalCandidate, ClipboardMatchKind,
    ClipboardSearchHit, EffectiveClipboardQuery, fold_search_text,
    parse_clipboard_query_at_with_sort, search_clipboard_lexical,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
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

/// Maximum PNG byte size accepted and persisted for copied images (8 MiB).
pub const MAX_IMAGE_PNG_BYTES: usize = 8 * 1024 * 1024;

/// Maximum thumbnail dimension (width or height) in pixels for clipboard image previews.
pub const THUMBNAIL_MAX_SIDE: u32 = 320;

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const MAX_DIB_PIXELS: u64 = 32_000_000;
const MAX_DIB_DIM: u32 = 16_384;
const MAX_HDROP_FILES: usize = 1024;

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

/// Returns true for whitespace, control codes, zero-width format chars, and object replacement
/// placeholders (`U+FFFC`) that Accessibility / UIA may report when no visible text is selected.
fn is_invisible_or_control_char(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_control()
        || matches!(
            ch,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFFC}'
        )
}

/// Returns a bounded copy of `text` that contains at least one visible non-control character.
pub(crate) fn bounded_non_empty_text(text: &str, max_bytes: usize) -> Option<String> {
    if !text.chars().any(|ch| !is_invisible_or_control_char(ch)) {
        return None;
    }
    let bounded = truncate_utf8_boundary(text, max_bytes);
    if !bounded.chars().any(|ch| !is_invisible_or_control_char(ch)) {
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

/// Returns the active Lumen application data root (portable or per-user default).
pub(crate) fn default_lumen_data_dir() -> PathBuf {
    crate::paths::lumen_data_dir()
}

/// Returns the current Unix epoch timestamp in seconds.
pub(crate) fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Returns the current Unix epoch timestamp in milliseconds.
pub(crate) fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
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
    pub image_data_uri: Option<String>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub source_app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_app_path: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default, alias = "captured_at")]
    pub captured_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_pasted_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_size: Option<u64>,
}

/// Returns the current local timezone offset from UTC in seconds (positive east of UTC),
/// used to resolve relative clipboard time filters such as `time:today` and `time:yesterday`.
#[cfg(windows)]
pub fn local_tz_offset_secs() -> i32 {
    #[repr(C)]
    #[derive(Default)]
    struct WinFileTime {
        low: u32,
        high: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimeAsFileTime(lp_system_time_as_file_time: *mut WinFileTime);
        fn FileTimeToLocalFileTime(
            lp_file_time: *const WinFileTime,
            lp_local_file_time: *mut WinFileTime,
        ) -> i32;
    }

    let mut utc = WinFileTime::default();
    let mut local = WinFileTime::default();
    unsafe {
        GetSystemTimeAsFileTime(&mut utc);
        if FileTimeToLocalFileTime(&utc, &mut local) == 0 {
            return 0;
        }
    }
    let utc_ticks = i128::from((u64::from(utc.high) << 32) | u64::from(utc.low));
    let local_ticks = i128::from((u64::from(local.high) << 32) | u64::from(local.low));
    let diff_secs = (local_ticks - utc_ticks) / 10_000_000;
    diff_secs.clamp(-86_400, 86_400) as i32
}

#[cfg(all(unix, target_pointer_width = "64"))]
pub fn local_tz_offset_secs() -> i32 {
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
        return 0;
    }
    let tm = unsafe { tm.assume_init() };
    i32::try_from(tm.tm_gmtoff.clamp(-86_400, 86_400)).unwrap_or(0)
}

#[cfg(all(not(windows), not(all(unix, target_pointer_width = "64"))))]
pub fn local_tz_offset_secs() -> i32 {
    0
}

/// Converts a [`ClipboardKindFilter`] to its canonical wire string (`"all" | "text" | "image" | "file" | "pinned"`).
pub const fn clipboard_kind_filter_as_str(filter: ClipboardKindFilter) -> &'static str {
    match filter {
        ClipboardKindFilter::All => "all",
        ClipboardKindFilter::Text => "text",
        ClipboardKindFilter::Image => "image",
        ClipboardKindFilter::File => "file",
        ClipboardKindFilter::Pinned => "pinned",
    }
}

/// Parses a wire string into [`ClipboardKindFilter`], defaulting unknown values to `All`.
pub fn parse_clipboard_kind_filter(raw: &str) -> ClipboardKindFilter {
    match raw.trim().to_ascii_lowercase().as_str() {
        "text" => ClipboardKindFilter::Text,
        "image" | "img" => ClipboardKindFilter::Image,
        "file" | "files" => ClipboardKindFilter::File,
        "pinned" | "pin" => ClipboardKindFilter::Pinned,
        _ => ClipboardKindFilter::All,
    }
}

/// Converts a [`ClipboardMatchKind`] to its canonical wire string.
pub const fn clipboard_match_kind_as_str(kind: ClipboardMatchKind) -> &'static str {
    match kind {
        ClipboardMatchKind::Exact => "exact",
        ClipboardMatchKind::Body => "body",
        ClipboardMatchKind::Ocr => "ocr",
        ClipboardMatchKind::FileBody => "file_body",
        ClipboardMatchKind::SemanticText => "semantic_text",
        ClipboardMatchKind::SemanticImage => "semantic_image",
        ClipboardMatchKind::Fuzzy => "fuzzy",
    }
}

fn default_text_kind() -> String {
    "text".to_string()
}

/// Returns the MIME type when `path` has a previewable raster/vector image extension.
pub fn clipboard_image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "svg" => Some("image/svg+xml"),
        _ => None,
    }
}

/// Returns `true` when `path` is a common image format safe for automatic clipboard preview.
pub fn is_previewable_image_path(path: &Path) -> bool {
    clipboard_image_mime_for_path(path).is_some()
}

fn display_file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path;
    }
    match trimmed.rsplit_once(['/', '\\']) {
        Some((_, name)) if !name.is_empty() => name,
        _ => trimmed,
    }
}

fn format_files_preview(paths: &[String], fallback_file_path: Option<&str>) -> String {
    let first = paths
        .first()
        .map(String::as_str)
        .or(fallback_file_path)
        .unwrap_or("");
    if first.is_empty() {
        return String::new();
    }
    let name = display_file_name(first);
    let total = if paths.is_empty() { 1 } else { paths.len() };
    if total <= 1 {
        name.to_string()
    } else {
        let extra = total - 1;
        if extra == 1 {
            format!("{name} (+1 file)")
        } else {
            format!("{name} (+{extra} files)")
        }
    }
}

impl ClipboardHistoryItem {
    pub fn matches_cleanup(&self, before_ms: u64, kind: &str) -> bool {
        !self.pinned
            && (kind == "all" || self.kind == kind)
            && self.last_pasted_ms.unwrap_or(self.captured_at_ms) < before_ms
    }

    /// Maps this item's stored `kind` string to the shared domain [`ClipboardItemKind`].
    pub fn domain_kind(&self) -> ClipboardItemKind {
        match self.kind.as_str() {
            "image" => ClipboardItemKind::Image,
            "files" => ClipboardItemKind::File,
            _ => ClipboardItemKind::Text,
        }
    }

    /// Returns a deterministic SHA-256 hex digest representing this item's searchable content.
    pub fn content_digest(&self) -> String {
        if let Some(sha) = self.sha256.as_deref().filter(|s| !s.is_empty())
            && self.ocr_text.is_none()
        {
            return sha.to_string();
        }
        let mut hasher = Sha256::new();
        hasher.update(self.kind.as_bytes());
        hasher.update(b"\0");
        if let Some(text) = &self.text {
            hasher.update(text.as_bytes());
        }
        hasher.update(b"\0");
        if let Some(ocr) = &self.ocr_text {
            hasher.update(ocr.as_bytes());
        }
        hasher.update(b"\0");
        if let Some(sha) = &self.sha256 {
            hasher.update(sha.as_bytes());
        }
        hasher.update(b"\0");
        for path in &self.paths {
            hasher.update(path.as_bytes());
            hasher.update(b"\n");
        }
        hasher.finalize_hex()
    }

    /// Returns a deterministic `(digest, trimmed_text)` pair for embedding this item's searchable
    /// text (body or OCR).
    pub fn text_embed_digest(&self) -> Option<(String, String)> {
        let raw = self
            .text
            .as_deref()
            .or(self.ocr_text.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let mut hasher = Sha256::new();
        hasher.update(b"text\0");
        hasher.update(raw.as_bytes());
        Some((hasher.finalize_hex(), raw.to_string()))
    }

    /// Returns `true` when this item is sensitive (either auto-expiring or matching secret/OTP policy).
    pub fn is_sensitive_for_indexing(&self) -> bool {
        self.expires_at_ms.is_some()
            || self.text.as_deref().is_some_and(is_sensitive_expiring_text)
            || self
                .ocr_text
                .as_deref()
                .is_some_and(is_sensitive_expiring_text)
    }

    /// Returns the effective in-memory byte size for structured `size:` filtering without ever
    /// touching disk or hydrating cloud files. Legacy JSON text entries missing `byte_size`
    /// compute `text.len()` in memory; file entries return `None`.
    pub fn effective_byte_size(&self) -> Option<u64> {
        self.byte_size
            .or_else(|| self.text.as_deref().map(|t| t.len() as u64))
    }

    /// Converts this stored entry to a shared-domain lexical search candidate.
    pub fn to_lexical_candidate(&self) -> ClipboardLexicalCandidate {
        let file_paths = if !self.paths.is_empty() {
            self.paths.clone()
        } else if self.kind == "files" {
            self.file_path.iter().cloned().collect()
        } else {
            Vec::new()
        };
        ClipboardLexicalCandidate {
            id: self.id.clone(),
            kind: self.domain_kind(),
            pinned: self.pinned,
            text: self.text.clone(),
            ocr_text: self.ocr_text.clone(),
            alias: self.alias.clone(),
            source_app: self.source_app.clone(),
            file_paths,
            captured_at_ms: Some(self.captured_at_ms),
            byte_size: self.effective_byte_size(),
            source_bundle_id: None,
        }
    }

    /// Returns the canonical vector-cache digest matching `LiveClipRef.digest` for text, OCR, and
    /// image embeddings of this clipboard entry.
    ///
    /// For legacy image items missing a non-empty `sha256`, hashes stable image identity
    /// (`kind` + `id` + `file_path`, strictly excluding `ocr_text`) so populating `ocr_text`
    /// never invalidates a cached `modality = "image"` vector.
    pub fn vector_digest(&self) -> String {
        if self.kind == "image" {
            if let Some(sha) = self.sha256.as_deref().filter(|s| !s.is_empty()) {
                return sha.to_string();
            }
            let mut hasher = Sha256::new();
            hasher.update(b"image\0");
            hasher.update(self.id.as_bytes());
            hasher.update(b"\0");
            if let Some(path) = &self.file_path {
                hasher.update(path.as_bytes());
            }
            hasher.finalize_hex()
        } else if let Some((text_digest, _)) = self.text_embed_digest() {
            text_digest
        } else {
            self.content_digest()
        }
    }

    /// Converts this stored entry to a lightweight [`LiveClipRef`] for enriched vector/file-body search.
    pub fn to_live_clip_ref(&self) -> LiveClipRef {
        let file_paths = if !self.paths.is_empty() {
            self.paths.clone()
        } else if self.kind == "files" {
            self.file_path.iter().cloned().collect()
        } else {
            Vec::new()
        };
        LiveClipRef {
            id: self.id.clone(),
            kind: self.domain_kind(),
            pinned: self.pinned,
            digest: self.vector_digest(),
            file_paths,
            sensitive: self.is_sensitive_for_indexing(),
            captured_at_ms: Some(self.captured_at_ms),
            byte_size: self.effective_byte_size(),
            source_app: self.source_app.clone(),
            source_bundle_id: None,
        }
    }

    /// Converts this stored entry to its UI-facing view model.
    pub fn to_view(&self) -> ClipboardItemView {
        self.to_view_with_match(None, None)
    }

    /// Converts this stored entry to its UI-facing view model with optional search match metadata.
    pub fn to_view_with_match(
        &self,
        match_kind: Option<ClipboardMatchKind>,
        match_excerpt: Option<String>,
    ) -> ClipboardItemView {
        let preview = if let Some(text) = &self.text {
            collapse_preview(text, 120)
        } else if self.kind == "files" {
            format_files_preview(&self.paths, self.file_path.as_deref())
        } else if self.kind == "image" {
            "Image".to_string()
        } else if let Some(path) = &self.file_path {
            display_file_name(path).to_string()
        } else {
            String::new()
        };

        ClipboardItemView {
            id: self.id.clone(),
            kind: self.kind.clone(),
            preview,
            text: self.text.clone(),
            file_path: self.file_path.clone(),
            image_data_uri: self.image_data_uri.clone(),
            paths: self.paths.clone(),
            source_app: self.source_app.clone(),
            source_app_icon: None,
            pinned: self.pinned,
            alias: self.alias.clone(),
            captured_at: self.captured_at_ms,
            expires_at_ms: if self.pinned {
                None
            } else {
                self.expires_at_ms
            },
            ocr_text: self.ocr_text.clone(),
            match_kind: match_kind.map(|k| clipboard_match_kind_as_str(k).to_string()),
            match_excerpt,
        }
    }

    /// Resolves a local resident image path eligible for on-demand offline OCR (`#168`),
    /// supporting captured screenshot PNGs (`kind == "image"`) and single copied raster image files.
    pub fn resolve_ocr_image_path(&self) -> Option<PathBuf> {
        if self.kind == "image" {
            let p = PathBuf::from(self.file_path.as_deref()?);
            return (!p.as_os_str().is_empty()).then_some(p);
        }
        if self.kind == "files" && self.paths.len() == 1 {
            let p = PathBuf::from(&self.paths[0]);
            let ext = p.extension()?.to_str()?.to_ascii_lowercase();
            if matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "bmp" | "webp" | "gif"
            ) {
                return Some(p);
            }
        }
        None
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum ClipboardHistoryFile {
    Envelope { items: Vec<ClipboardHistoryItem> },
    List(Vec<ClipboardHistoryItem>),
}

/// Typed outcome returned when recording an entry into [`ClipboardHistoryStore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardRecordOutcome {
    /// A new item was inserted at index 0, or a non-top duplicate (`existing_idx > 0`) was promoted to index 0.
    Recorded(ClipboardHistoryItem),
    /// The copied payload is identical to the entry already at index 0 (`existing_idx == 0`);
    /// no list mutation or `clipboard-history.json` disk rewrite is required.
    AlreadyTop(ClipboardHistoryItem),
    /// The payload was empty, invalid, oversized, or all slots were occupied by pinned entries.
    Skipped,
}

impl ClipboardRecordOutcome {
    /// Converts the outcome into `Option<ClipboardHistoryItem>`, returning `Some` for both
    /// [`Self::Recorded`] and [`Self::AlreadyTop`].
    pub fn into_item(self) -> Option<ClipboardHistoryItem> {
        match self {
            Self::Recorded(item) | Self::AlreadyTop(item) => Some(item),
            Self::Skipped => None,
        }
    }

    /// Returns a reference to the recorded or already-top item, if any.
    pub fn item(&self) -> Option<&ClipboardHistoryItem> {
        match self {
            Self::Recorded(item) | Self::AlreadyTop(item) => Some(item),
            Self::Skipped => None,
        }
    }

    /// Returns `true` only when the store's persistent list actually changed ([`Self::Recorded`]).
    pub fn did_mutate(&self) -> bool {
        matches!(self, Self::Recorded(_))
    }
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
        save_clipboard_items_atomic(&self.path, &self.items)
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
        self.record_text_with_outcome(text, now_ms, source_app)
            .into_item()
    }

    /// Records copied plain text and returns a [`ClipboardRecordOutcome`] distinguishing
    /// newly inserted/promoted items (`Recorded`) from consecutive identical copies of the
    /// already-top entry (`AlreadyTop`), avoiding redundant list mutation and disk rewrites.
    pub fn record_text_with_outcome(
        &mut self,
        text: &str,
        now_ms: u64,
        source_app: Option<String>,
    ) -> ClipboardRecordOutcome {
        self.record_text_with_ttl(text, now_ms, source_app, 0)
    }

    /// Records copied plain text and assigns `expires_at_ms = Some(now_ms + ttl_secs * 1000)` when
    /// `ttl_secs > 0` and [`lumen_domain::clipboard_policy::is_sensitive_expiring_text`] classifies
    /// the bounded text as a high-confidence secret token or contextual OTP (`#168`).
    /// Pinned items never receive an expiry timestamp.
    pub fn record_text_with_ttl(
        &mut self,
        text: &str,
        now_ms: u64,
        source_app: Option<String>,
        sensitive_ttl_secs: u64,
    ) -> ClipboardRecordOutcome {
        self.record_text_with_source_path(text, now_ms, source_app, None, sensitive_ttl_secs)
    }

    /// Variant of [`Self::record_text_with_ttl`] that also persists the originating executable
    /// path (`source_app_path`) for zero-base64 virtual icon resolution (`#173`).
    pub fn record_text_with_source_path(
        &mut self,
        text: &str,
        now_ms: u64,
        source_app: Option<String>,
        source_app_path: Option<String>,
        sensitive_ttl_secs: u64,
    ) -> ClipboardRecordOutcome {
        let Some(bounded) = bounded_non_empty_text(text, MAX_ITEM_TEXT_BYTES) else {
            return ClipboardRecordOutcome::Skipped;
        };
        let normalized_ttl =
            lumen_domain::clipboard_policy::normalize_sensitive_ttl_secs(sensitive_ttl_secs);
        let computed_expiry = (normalized_ttl > 0
            && lumen_domain::clipboard_policy::is_sensitive_expiring_text(&bounded))
        .then(|| now_ms.saturating_add(normalized_ttl.saturating_mul(1_000)));
        let clean_source_path = source_app_path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());

        if let Some(existing_idx) = self
            .items
            .iter()
            .position(|item| item.kind == "text" && item.text.as_deref() == Some(bounded.as_str()))
        {
            if existing_idx == 0 {
                let desired_expiry = if self.items[0].pinned {
                    None
                } else {
                    computed_expiry
                };
                let mut mutated = false;
                if self.items[0].expires_at_ms != desired_expiry {
                    self.items[0].expires_at_ms = desired_expiry;
                    mutated = true;
                }
                if self.items[0].source_app_path.is_none() && clean_source_path.is_some() {
                    self.items[0].source_app_path = clean_source_path;
                    mutated = true;
                }
                let text_len = bounded.len() as u64;
                if self.items[0].byte_size != Some(text_len) {
                    self.items[0].byte_size = Some(text_len);
                    mutated = true;
                }
                if mutated {
                    return ClipboardRecordOutcome::Recorded(self.items[0].clone());
                }
                return ClipboardRecordOutcome::AlreadyTop(self.items[0].clone());
            }
            let mut item = self.items.remove(existing_idx);
            item.captured_at_ms = now_ms;
            item.byte_size = Some(bounded.len() as u64);
            if source_app.is_some() {
                item.source_app = source_app;
            }
            if clean_source_path.is_some() {
                item.source_app_path = clean_source_path;
            }
            item.expires_at_ms = if item.pinned { None } else { computed_expiry };
            self.items.insert(0, item.clone());
            return ClipboardRecordOutcome::Recorded(item);
        }

        // Preserve pinned entries strictly: if all slots are pinned, skip new unpinned insert.
        let pinned_count = self.items.iter().filter(|item| item.pinned).count();
        if pinned_count >= self.max_items {
            return ClipboardRecordOutcome::Skipped;
        }

        let seq = ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let byte_size = Some(bounded.len() as u64);
        let item = ClipboardHistoryItem {
            id: format!("clip-{now_ms}-{seq}"),
            kind: "text".to_string(),
            text: Some(bounded),
            file_path: None,
            image_data_uri: None,
            paths: Vec::new(),
            sha256: None,
            source_app,
            source_app_path: clean_source_path,
            pinned: false,
            alias: None,
            captured_at_ms: now_ms,
            last_pasted_ms: None,
            expires_at_ms: computed_expiry,
            ocr_text: None,
            byte_size,
        };
        self.items.insert(0, item.clone());
        self.prune_unpinned_to_limit();
        ClipboardRecordOutcome::Recorded(item)
    }

    /// Records a copied PNG image (`<= 8 MiB`), deduplicating identical images by SHA-256,
    /// persisting the PNG under `<store_parent>/clipboard-media/<id>.png` with private ACLs,
    /// and evicting oldest unpinned items (and their orphaned media) past `max_items`.
    pub fn record_image(
        &mut self,
        png_bytes: &[u8],
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
        now_ms: u64,
    ) -> Option<ClipboardHistoryItem> {
        self.record_image_with_outcome(png_bytes, thumbnail_data_uri, source_app, now_ms)
            .into_item()
    }

    /// Variant of [`Self::record_image`] returning a [`ClipboardRecordOutcome`] so consecutive
    /// identical copies of the top image skip redundant PNG and JSON disk rewrites.
    pub fn record_image_with_outcome(
        &mut self,
        png_bytes: &[u8],
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
        now_ms: u64,
    ) -> ClipboardRecordOutcome {
        self.record_image_with_source_path(png_bytes, thumbnail_data_uri, source_app, None, now_ms)
    }

    /// Variant of [`Self::record_image_with_outcome`] that also persists `source_app_path` (`#173`).
    pub fn record_image_with_source_path(
        &mut self,
        png_bytes: &[u8],
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
        source_app_path: Option<String>,
        now_ms: u64,
    ) -> ClipboardRecordOutcome {
        if png_bytes.is_empty()
            || png_bytes.len() > MAX_IMAGE_PNG_BYTES
            || !png_bytes.starts_with(PNG_MAGIC)
        {
            return ClipboardRecordOutcome::Skipped;
        }
        let thumbnail_data_uri = thumbnail_data_uri.filter(|s| !s.trim().is_empty());
        let clean_source_path = source_app_path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());
        let mut hasher = Sha256::new();
        hasher.update(png_bytes);
        let digest = hasher.finalize_hex();

        if let Some(existing_idx) = self.items.iter().position(|item| {
            item.kind == "image" && item.sha256.as_deref() == Some(digest.as_str())
        }) {
            let existing_media_ok = self.items[existing_idx]
                .file_path
                .as_deref()
                .is_some_and(|p| Path::new(p).is_file());
            if existing_idx == 0 && existing_media_ok {
                let mut mutated = false;
                if self.items[0].source_app_path.is_none() && clean_source_path.is_some() {
                    self.items[0].source_app_path = clean_source_path;
                    mutated = true;
                }
                if self.items[0].byte_size.is_none() {
                    self.items[0].byte_size = Some(png_bytes.len() as u64);
                    mutated = true;
                }
                if mutated {
                    return ClipboardRecordOutcome::Recorded(self.items[0].clone());
                }
                return ClipboardRecordOutcome::AlreadyTop(self.items[0].clone());
            }
            let mut item = self.items.remove(existing_idx);
            let media_path = item
                .file_path
                .as_deref()
                .map(PathBuf::from)
                .unwrap_or_else(|| self.media_file_path(&item.id));
            if !media_path.is_file() {
                let Ok(()) = write_private_atomic(&media_path, png_bytes) else {
                    return ClipboardRecordOutcome::Skipped;
                };
                item.file_path = Some(media_path.to_string_lossy().into_owned());
            }
            item.captured_at_ms = now_ms;
            item.byte_size = Some(png_bytes.len() as u64);
            if source_app.is_some() {
                item.source_app = source_app;
            }
            if clean_source_path.is_some() {
                item.source_app_path = clean_source_path;
            }
            if item.image_data_uri.is_none() && thumbnail_data_uri.is_some() {
                item.image_data_uri = thumbnail_data_uri;
            }
            self.items.insert(0, item.clone());
            return ClipboardRecordOutcome::Recorded(item);
        }

        let pinned_count = self.items.iter().filter(|item| item.pinned).count();
        if pinned_count >= self.max_items {
            return ClipboardRecordOutcome::Skipped;
        }

        let seq = ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let id = format!("clip-{now_ms}-{seq}");
        let media_path = self.media_file_path(&id);
        let Ok(()) = write_private_atomic(&media_path, png_bytes) else {
            return ClipboardRecordOutcome::Skipped;
        };

        let item = ClipboardHistoryItem {
            id,
            kind: "image".to_string(),
            text: None,
            file_path: Some(media_path.to_string_lossy().into_owned()),
            image_data_uri: thumbnail_data_uri,
            paths: Vec::new(),
            sha256: Some(digest),
            source_app,
            source_app_path: clean_source_path,
            pinned: false,
            alias: None,
            captured_at_ms: now_ms,
            last_pasted_ms: None,
            expires_at_ms: None,
            ocr_text: None,
            byte_size: Some(png_bytes.len() as u64),
        };
        self.items.insert(0, item.clone());
        self.prune_unpinned_to_limit();
        ClipboardRecordOutcome::Recorded(item)
    }

    /// Records a copied file path list without opening, stating, or hydrating any path.
    pub fn record_files(
        &mut self,
        paths: Vec<String>,
        source_app: Option<String>,
        now_ms: u64,
    ) -> Option<ClipboardHistoryItem> {
        self.record_files_with_outcome(paths, source_app, now_ms)
            .into_item()
    }

    /// Variant of [`Self::record_files`] returning a [`ClipboardRecordOutcome`] so consecutive
    /// identical file copies of the already-top entry skip list mutation and disk rewrites.
    pub fn record_files_with_outcome(
        &mut self,
        paths: Vec<String>,
        source_app: Option<String>,
        now_ms: u64,
    ) -> ClipboardRecordOutcome {
        self.record_files_with_source_path(paths, source_app, None, now_ms)
    }

    /// Variant of [`Self::record_files_with_outcome`] that also persists `source_app_path` (`#173`).
    pub fn record_files_with_source_path(
        &mut self,
        paths: Vec<String>,
        source_app: Option<String>,
        source_app_path: Option<String>,
        now_ms: u64,
    ) -> ClipboardRecordOutcome {
        let mut seen = HashSet::new();
        let mut sanitized = Vec::new();
        for raw in paths {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.contains('\0') {
                continue;
            }
            if seen.insert(trimmed.to_string()) {
                sanitized.push(trimmed.to_string());
                if sanitized.len() >= MAX_HDROP_FILES {
                    break;
                }
            }
        }
        if sanitized.is_empty() {
            return ClipboardRecordOutcome::Skipped;
        }
        let clean_source_path = source_app_path
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty());

        if let Some(existing_idx) = self
            .items
            .iter()
            .position(|item| item.kind == "files" && item.paths == sanitized)
        {
            if existing_idx == 0 {
                if self.items[0].source_app_path.is_none() && clean_source_path.is_some() {
                    self.items[0].source_app_path = clean_source_path;
                    return ClipboardRecordOutcome::Recorded(self.items[0].clone());
                }
                return ClipboardRecordOutcome::AlreadyTop(self.items[0].clone());
            }
            let mut item = self.items.remove(existing_idx);
            item.captured_at_ms = now_ms;
            if source_app.is_some() {
                item.source_app = source_app;
            }
            if clean_source_path.is_some() {
                item.source_app_path = clean_source_path;
            }
            self.items.insert(0, item.clone());
            return ClipboardRecordOutcome::Recorded(item);
        }

        let pinned_count = self.items.iter().filter(|item| item.pinned).count();
        if pinned_count >= self.max_items {
            return ClipboardRecordOutcome::Skipped;
        }

        let seq = ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let first = sanitized.first().cloned();
        let item = ClipboardHistoryItem {
            id: format!("clip-{now_ms}-{seq}"),
            kind: "files".to_string(),
            text: None,
            file_path: first,
            image_data_uri: None,
            paths: sanitized,
            sha256: None,
            source_app,
            source_app_path: clean_source_path,
            pinned: false,
            alias: None,
            captured_at_ms: now_ms,
            last_pasted_ms: None,
            expires_at_ms: None,
            ocr_text: None,
            byte_size: None,
        };
        self.items.insert(0, item.clone());
        self.prune_unpinned_to_limit();
        ClipboardRecordOutcome::Recorded(item)
    }

    /// Toggles `pinned` on the entry matching `id`, returning the new state if found.
    /// Pinning an item clears any auto-expiry deadline (`expires_at_ms = None`) so pinned items never expire.
    pub fn toggle_pin(&mut self, id: &str) -> Option<bool> {
        let item = self.items.iter_mut().find(|item| item.id == id)?;
        item.pinned = !item.pinned;
        if item.pinned {
            item.expires_at_ms = None;
        }
        Some(item.pinned)
    }

    /// Removes unpinned sensitive entries whose `expires_at_ms <= now_ms` (`#168`),
    /// returning the number of expired items evicted. Pinned entries are strictly immune.
    pub fn purge_expired(&mut self, now_ms: u64) -> usize {
        self.remove_matching(|item| {
            !item.pinned && item.expires_at_ms.is_some_and(|exp| exp <= now_ms)
        })
    }

    /// Returns the earliest pending `expires_at_ms` across unpinned items, if any.
    pub fn next_expiry_ms(&self) -> Option<u64> {
        self.items
            .iter()
            .filter(|item| !item.pinned)
            .filter_map(|item| item.expires_at_ms)
            .min()
    }

    /// Deletes the entry matching `id`, returning `true` when an entry was removed.
    pub fn delete(&mut self, id: &str) -> bool {
        let mut removed = Vec::new();
        let mut idx = 0;
        while idx < self.items.len() {
            if self.items[idx].id == id {
                removed.push(self.items.remove(idx));
            } else {
                idx += 1;
            }
        }
        if removed.is_empty() {
            return false;
        }
        self.cleanup_media_for_removed(&removed);
        true
    }

    /// Updates the text content of an existing `kind == "text"` entry in place.
    ///
    /// Refuses non-text items (`image`, `files`) and empty/invisible text. If another text entry
    /// already holds identical bounded text, merges its `pinned` flag and alias and removes the
    /// duplicate entry cleanly.
    pub fn update_text(
        &mut self,
        id: &str,
        new_text: &str,
    ) -> std::result::Result<Option<ClipboardHistoryItem>, &'static str> {
        let Some(mut idx) = self.items.iter().position(|item| item.id == id) else {
            return Ok(None);
        };
        if self.items[idx].kind != "text" {
            return Err("only text clipboard items can be edited");
        }
        let Some(bounded) = bounded_non_empty_text(new_text, MAX_ITEM_TEXT_BYTES) else {
            return Err("clipboard text cannot be empty");
        };

        let mut merged_pinned = self.items[idx].pinned;
        let mut merged_alias = self.items[idx].alias.clone();
        let mut scan = 0usize;
        while scan < self.items.len() {
            if scan != idx
                && self.items[scan].kind == "text"
                && self.items[scan].text.as_deref() == Some(bounded.as_str())
            {
                let dup = self.items.remove(scan);
                merged_pinned = merged_pinned || dup.pinned;
                if merged_alias.is_none() {
                    merged_alias = dup.alias;
                }
                if scan < idx {
                    idx -= 1;
                }
            } else {
                scan += 1;
            }
        }

        let item = &mut self.items[idx];
        item.byte_size = Some(bounded.len() as u64);
        item.text = Some(bounded);
        item.pinned = merged_pinned;
        if merged_pinned {
            item.expires_at_ms = None;
        }
        item.alias = merged_alias;
        item.captured_at_ms = current_unix_ms();
        Ok(Some(item.clone()))
    }

    /// Non-destructively merges 2 or more `kind == "text"` entries in the caller's exact `ids`
    /// order using `separator`, recording the merged entry at the front of history.
    pub fn merge_texts(&mut self, ids: &[String], separator: &str) -> Option<ClipboardHistoryItem> {
        let mut seen = HashSet::new();
        let mut parts = Vec::new();
        for raw_id in ids {
            if !seen.insert(raw_id.as_str()) {
                continue;
            }
            let Some(item) = self.items.iter().find(|it| it.id == *raw_id) else {
                continue;
            };
            if item.kind != "text" {
                continue;
            }
            if let Some(text) = item.text.as_deref().filter(|t| !t.is_empty()) {
                parts.push(text.to_string());
            }
        }
        if parts.len() < 2 {
            return None;
        }
        let merged = parts.join(separator);
        self.record_text_with_source(&merged, current_unix_ms(), Some("Lumen".to_string()))
    }

    /// Deletes all entries whose IDs are in `ids`, cleaning up orphaned image media files,
    /// and returns the number of entries removed.
    pub fn delete_many(&mut self, ids: &[String]) -> usize {
        if ids.is_empty() {
            return 0;
        }
        let targets: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if targets.contains(item.id.as_str()) {
                removed.push(item);
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        let count = removed.len();
        if count > 0 {
            self.cleanup_media_for_removed(&removed);
        }
        count
    }

    /// Removes all unpinned entries while keeping pinned entries intact.
    pub fn clear_unpinned(&mut self) -> usize {
        self.remove_matching(|item| !item.pinned)
    }

    pub fn remove_matching(&mut self, matches: impl Fn(&ClipboardHistoryItem) -> bool) -> usize {
        let mut removed = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for item in self.items.drain(..) {
            if !matches(&item) {
                kept.push(item);
            } else {
                removed.push(item);
            }
        }
        self.items = kept;
        let count = removed.len();
        self.cleanup_media_for_removed(&removed);
        count
    }

    /// Removes all entries including pinned entries.
    pub fn clear_all(&mut self) -> usize {
        let removed = std::mem::take(&mut self.items);
        let count = removed.len();
        self.cleanup_media_for_removed(&removed);
        count
    }

    /// Updates `ocr_text` for the entry matching `id` in memory (UTF-8 bounded to
    /// `MAX_ITEM_TEXT_BYTES`). Returns `true` when the item exists and its `ocr_text` changed.
    pub fn set_ocr_text_in_memory(&mut self, id: &str, ocr_text: Option<String>) -> bool {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return false;
        };
        let normalized = ocr_text.and_then(|raw| bounded_non_empty_text(&raw, MAX_ITEM_TEXT_BYTES));
        if item.ocr_text == normalized {
            return false;
        }
        item.ocr_text = normalized;
        true
    }

    /// Updates `ocr_text` for the entry matching `id` (UTF-8 bounded to `MAX_ITEM_TEXT_BYTES`)
    /// and atomically persists `clipboard-history.json`. Returns `true` when updated.
    pub fn set_ocr_text(&mut self, id: &str, ocr_text: Option<String>) -> bool {
        if !self.set_ocr_text_in_memory(id, ocr_text) {
            return false;
        }
        let _ = self.save();
        true
    }

    /// Returns deduplicated most-recent non-empty `source_app` names from clipboard history
    /// (up to `limit`, preserving recency order).
    pub fn recent_source_apps(&self, limit: usize) -> Vec<String> {
        if limit == 0 {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut out = Vec::with_capacity(limit.min(8));
        for item in &self.items {
            let Some(app) = item
                .source_app
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let folded = fold_search_text(app);
            if !folded.is_empty() && seen.insert(folded) {
                out.push(app.to_string());
                if out.len() >= limit {
                    break;
                }
            }
        }
        out
    }

    /// Searches stored history items with explicit type filtering, UI sort order, structured
    /// query parsing, and explicit wall-clock timestamp + local timezone offset.
    pub fn search_lexical_hits_at_with_sort(
        &self,
        query: &str,
        filter: ClipboardKindFilter,
        ui_sort: SearchSort,
        limit: usize,
        now_ms: Option<u64>,
        tz_offset_secs: i32,
    ) -> (EffectiveClipboardQuery, Vec<ClipboardSearchHit>) {
        let effective =
            parse_clipboard_query_at_with_sort(query, filter, ui_sort, now_ms, tz_offset_secs);
        if limit == 0 || self.items.is_empty() {
            return (effective, Vec::new());
        }
        let candidates: Vec<ClipboardLexicalCandidate> = self
            .items
            .iter()
            .map(ClipboardHistoryItem::to_lexical_candidate)
            .collect();
        let hits = search_clipboard_lexical(&candidates, &effective, limit);
        (effective, hits)
    }

    /// Searches stored history items with explicit type filtering, structured query parsing, and
    /// explicit wall-clock timestamp + local timezone offset.
    pub fn search_lexical_hits_at(
        &self,
        query: &str,
        filter: ClipboardKindFilter,
        limit: usize,
        now_ms: Option<u64>,
        tz_offset_secs: i32,
    ) -> (EffectiveClipboardQuery, Vec<ClipboardSearchHit>) {
        self.search_lexical_hits_at_with_sort(
            query,
            filter,
            SearchSort::Relevance,
            limit,
            now_ms,
            tz_offset_secs,
        )
    }

    /// Searches stored history items with explicit type filtering, UI sort order, and structured
    /// query parsing via [`lumen_domain::clipboard_search`], returning raw lexical hits for
    /// downstream fusion.
    pub fn search_lexical_hits_with_sort(
        &self,
        query: &str,
        filter: ClipboardKindFilter,
        ui_sort: SearchSort,
        limit: usize,
    ) -> (EffectiveClipboardQuery, Vec<ClipboardSearchHit>) {
        self.search_lexical_hits_at_with_sort(
            query,
            filter,
            ui_sort,
            limit,
            Some(current_unix_ms()),
            local_tz_offset_secs(),
        )
    }

    /// Searches stored history items with explicit type filtering and structured query parsing
    /// via [`lumen_domain::clipboard_search`], returning raw lexical hits for downstream fusion.
    pub fn search_lexical_hits(
        &self,
        query: &str,
        filter: ClipboardKindFilter,
        limit: usize,
    ) -> (EffectiveClipboardQuery, Vec<ClipboardSearchHit>) {
        self.search_lexical_hits_with_sort(query, filter, SearchSort::Relevance, limit)
    }

    /// Builds a per-item `(captured_at_ms, byte_size)` lookup table for explicit-sort fusion via
    /// [`lumen_domain::clipboard_search::fuse_clipboard_hits_sorted`].
    pub fn sort_metadata_map(&self) -> HashMap<String, (u64, Option<u64>)> {
        self.items
            .iter()
            .map(|item| {
                (
                    item.id.clone(),
                    (item.captured_at_ms, item.effective_byte_size()),
                )
            })
            .collect()
    }

    /// Hydrates ranked [`ClipboardSearchHit`]s into UI-facing [`ClipboardItemView`]s,
    /// attaching `match_kind` and `match_excerpt` whenever `has_terms` is `true`.
    pub fn hydrate_hits(
        &self,
        hits: &[ClipboardSearchHit],
        has_terms: bool,
    ) -> Vec<ClipboardItemView> {
        if hits.is_empty() {
            return Vec::new();
        }
        let by_id: HashMap<&str, &ClipboardHistoryItem> = self
            .items
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect();
        hits.iter()
            .filter_map(|hit| {
                let item = by_id.get(hit.id.as_str())?;
                Some(if has_terms {
                    item.to_view_with_match(Some(hit.match_kind), hit.excerpt.clone())
                } else {
                    item.to_view()
                })
            })
            .collect()
    }

    /// Searches stored history items using [`lumen_domain::clipboard_search`] across text,
    /// `ocr_text`, alias, source app, file path, and copied file lists, honoring `filter` and
    /// inline filter tokens (`type:img`, `图片:发票`, bare `文件`, etc.).
    pub fn search_with_filter(
        &self,
        query: &str,
        filter: ClipboardKindFilter,
        limit: usize,
    ) -> (EffectiveClipboardQuery, Vec<ClipboardItemView>) {
        let (effective, hits) = self.search_lexical_hits(query, filter, limit);
        let has_terms = !effective.terms.is_empty();
        let views = self.hydrate_hits(&hits, has_terms);
        (effective, views)
    }

    /// Searches stored history items via [`Self::search_with_filter`] with [`ClipboardKindFilter::All`].
    pub fn search(&self, query: &str, limit: usize) -> Vec<ClipboardItemView> {
        self.search_with_filter(query, ClipboardKindFilter::All, limit)
            .1
    }

    /// Returns stored item for `id`, if present.
    pub fn get_item(&self, id: &str) -> Option<&ClipboardHistoryItem> {
        self.items.iter().find(|item| item.id == id)
    }

    /// Returns stored text for `id`, if present.
    pub fn get_text(&self, id: &str) -> Option<&str> {
        self.items
            .iter()
            .find(|item| item.id == id)
            .and_then(|item| item.text.as_deref())
    }

    fn media_dir(&self) -> PathBuf {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .join("clipboard-media")
    }

    fn media_file_path(&self, id: &str) -> PathBuf {
        self.media_dir().join(format!("{id}.png"))
    }

    fn cleanup_media_for_removed(&self, removed: &[ClipboardHistoryItem]) {
        let media_dir = self.media_dir();
        for item in removed {
            if item.kind != "image" {
                continue;
            }
            let default_media = self.media_file_path(&item.id);
            if !self.items.iter().any(|other| other.id == item.id) {
                let _ = fs::remove_file(&default_media);
            }
            if let Some(stored) = &item.file_path {
                let stored_path = Path::new(stored);
                if stored_path != default_media
                    && stored_path.parent() == Some(media_dir.as_path())
                    && !self.items.iter().any(|other| {
                        other.kind == "image" && other.file_path.as_deref() == Some(stored.as_str())
                    })
                {
                    let _ = fs::remove_file(stored_path);
                }
            }
        }
    }

    fn prune_unpinned_to_limit(&mut self) {
        let mut removed = Vec::new();
        while self.items.len() > self.max_items {
            if let Some(oldest_unpinned) = self.items.iter().rposition(|item| !item.pinned) {
                removed.push(self.items.remove(oldest_unpinned));
            } else {
                break;
            }
        }
        if !removed.is_empty() {
            self.cleanup_media_for_removed(&removed);
        }
    }
}

/// Atomically writes `items` to `path` as formatted JSON with private permissions.
pub(crate) fn save_clipboard_items_atomic(
    path: &Path,
    items: &[ClipboardHistoryItem],
) -> Result<()> {
    let envelope = serde_json::json!({
        "items": items,
    });
    let mut payload = serde_json::to_vec_pretty(&envelope)?;
    payload.push(b'\n');
    write_private_atomic(path, &payload)
}

#[derive(Default)]
struct ClipboardWriterState {
    pending: Option<(PathBuf, Vec<ClipboardHistoryItem>)>,
    submitted_gen: u64,
    completed_gen: u64,
    last_error: Option<String>,
    shutdown: bool,
}

/// Single coalescing background writer that offloads `clipboard-history.json` serialization
/// and atomic disk persistence (`sync_all` + ACL + rename) off the Win32 UI thread.
///
/// The worker thread is spawned lazily on the first write so fresh installs with clipboard
/// history disabled incur zero background thread overhead.
pub struct ClipboardAsyncWriter {
    shared: Arc<(Mutex<ClipboardWriterState>, Condvar)>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Default for ClipboardAsyncWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardAsyncWriter {
    pub fn new() -> Self {
        Self {
            shared: Arc::new((Mutex::new(ClipboardWriterState::default()), Condvar::new())),
            worker: Mutex::new(None),
        }
    }

    fn ensure_worker_started(&self) {
        let mut handle_guard = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if handle_guard.is_some() {
            return;
        }
        let shared = Arc::clone(&self.shared);
        let spawned = std::thread::Builder::new()
            .name("lumen-win-clipboard-writer".to_string())
            .spawn(move || {
                let (lock, cvar) = &*shared;
                loop {
                    let (job, target_gen) = {
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some(next) = guard.pending.take() {
                                break (next, guard.submitted_gen);
                            }
                            if guard.shutdown {
                                return;
                            }
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let (path, items) = job;
                    let result = save_clipboard_items_atomic(&path, &items);
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    guard.completed_gen = guard.completed_gen.max(target_gen);
                    guard.last_error = result.err().map(|err| err.to_string());
                    cvar.notify_all();
                }
            });
        match spawned {
            Ok(handle) => {
                *handle_guard = Some(handle);
            }
            Err(spawn_err) => {
                // Fallback only if OS refuses thread creation: drain synchronously so no data is lost.
                drop(handle_guard);
                let (lock, cvar) = &*self.shared;
                let pending = {
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    guard.pending.take().map(|job| (job, guard.submitted_gen))
                };
                if let Some(((path, items), target_gen)) = pending {
                    let result = save_clipboard_items_atomic(&path, &items);
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    guard.completed_gen = guard.completed_gen.max(target_gen);
                    guard.last_error = result
                        .err()
                        .map(|err| err.to_string())
                        .or_else(|| Some(format!("clipboard writer spawn fallback: {spawn_err}")));
                    cvar.notify_all();
                }
            }
        }
    }

    /// Enqueues the latest clipboard snapshot for coalesced background persistence without
    /// blocking the caller on JSON formatting or disk I/O.
    pub fn enqueue(&self, path: PathBuf, items: Vec<ClipboardHistoryItem>) {
        {
            let (lock, cvar) = &*self.shared;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.submitted_gen = guard.submitted_gen.saturating_add(1);
            guard.pending = Some((path, items));
            cvar.notify_all();
        }
        self.ensure_worker_started();
    }

    /// Blocks until all previously enqueued clipboard snapshots have been written to disk.
    /// Returns immediately without spawning a thread when no writes have been enqueued.
    pub fn flush(&self) -> Result<()> {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let target = guard.submitted_gen;
        if target == 0 {
            return Ok(());
        }
        while guard.completed_gen < target {
            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        if let Some(err) = &guard.last_error {
            anyhow::bail!("{err}");
        }
        Ok(())
    }

    /// Enqueues `items` through the single writer and blocks until the write completes,
    /// guaranteeing strict ordering with any in-flight background `WM_CLIPBOARDUPDATE` write.
    pub fn save_and_flush(&self, path: PathBuf, items: Vec<ClipboardHistoryItem>) -> Result<()> {
        self.enqueue(path, items);
        self.flush()
    }

    #[cfg(test)]
    pub(crate) fn has_spawned_worker(&self) -> bool {
        self.worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
}

impl Drop for ClipboardAsyncWriter {
    fn drop(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            cvar.notify_all();
        }
        let handle = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn extract_mask_channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let shifted = (pixel & mask) >> shift;
    let bits = (mask >> shift).count_ones();
    if bits == 0 {
        return 0;
    }
    if bits >= 8 {
        (shifted >> (bits - 8)) as u8
    } else {
        let max_val = (1u32 << bits) - 1;
        ((shifted * 255) / max_val) as u8
    }
}

/// Decodes a Windows `CF_DIB` (`BITMAPINFOHEADER`) or `CF_DIBV5` (`BITMAPV5HEADER`)
/// buffer (24bpp or 32bpp, top-down or bottom-up, `BI_RGB` or `BI_BITFIELDS`) into
/// top-down RGBA8 `(width, height, rgba_bytes)`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn dib_to_rgba(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;

    if dib.len() < 40 {
        return None;
    }
    let bi_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if bi_size < 40 || bi_size > dib.len() {
        return None;
    }
    let bi_width = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let bi_height = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    if bi_width <= 0 || bi_height == 0 {
        return None;
    }
    let width = bi_width as u32;
    let top_down = bi_height < 0;
    let height = bi_height.unsigned_abs();
    if width > MAX_DIB_DIM
        || height > MAX_DIB_DIM
        || u64::from(width) * u64::from(height) > MAX_DIB_PIXELS
    {
        return None;
    }

    let planes = u16::from_le_bytes(dib[12..14].try_into().ok()?);
    let bpp = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?) as usize;
    if planes != 1 || (bpp != 24 && bpp != 32) || clr_used > 256 {
        return None;
    }

    let (masks, bitfields_extra) = if compression == BI_RGB {
        (None, 0usize)
    } else if compression == BI_BITFIELDS && bpp == 32 {
        if bi_size == 40 {
            if dib.len() < 52 {
                return None;
            }
            let r = u32::from_le_bytes(dib[40..44].try_into().ok()?);
            let g = u32::from_le_bytes(dib[44..48].try_into().ok()?);
            let b = u32::from_le_bytes(dib[48..52].try_into().ok()?);
            (Some((r, g, b, 0u32)), 12usize)
        } else if bi_size >= 56 {
            let r = u32::from_le_bytes(dib[40..44].try_into().ok()?);
            let g = u32::from_le_bytes(dib[44..48].try_into().ok()?);
            let b = u32::from_le_bytes(dib[48..52].try_into().ok()?);
            let a = u32::from_le_bytes(dib[52..56].try_into().ok()?);
            (Some((r, g, b, a)), 0usize)
        } else if bi_size >= 52 {
            let r = u32::from_le_bytes(dib[40..44].try_into().ok()?);
            let g = u32::from_le_bytes(dib[44..48].try_into().ok()?);
            let b = u32::from_le_bytes(dib[48..52].try_into().ok()?);
            (Some((r, g, b, 0u32)), 0usize)
        } else {
            return None;
        }
    } else {
        return None;
    };

    let palette_bytes = clr_used.checked_mul(4)?;
    let pixel_offset = bi_size
        .checked_add(bitfields_extra)?
        .checked_add(palette_bytes)?;
    let bytes_per_pixel = usize::from(bpp / 8);
    let row_bytes = (width as usize).checked_mul(bytes_per_pixel)?;
    let stride = row_bytes.checked_add(3)? & !3;
    let total_pixel_bytes = stride.checked_mul(height as usize)?;
    let end_offset = pixel_offset.checked_add(total_pixel_bytes)?;
    if end_offset > dib.len() {
        return None;
    }

    let out_len = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    let mut rgba = vec![0u8; out_len];
    let mut any_nonzero_alpha = false;
    let w_usize = width as usize;
    let h_usize = height as usize;

    for y in 0..h_usize {
        let src_y = if top_down { y } else { h_usize - 1 - y };
        let src_start = pixel_offset + src_y * stride;
        let src_row = &dib[src_start..src_start + row_bytes];
        let dst_row = &mut rgba[y * w_usize * 4..(y + 1) * w_usize * 4];

        if bpp == 24 {
            for (src, dst) in src_row
                .as_chunks::<3>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = 255;
            }
        } else if let Some((r_mask, g_mask, b_mask, a_mask)) = masks {
            for (src, dst) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                let px = u32::from_le_bytes([src[0], src[1], src[2], src[3]]);
                dst[0] = extract_mask_channel(px, r_mask);
                dst[1] = extract_mask_channel(px, g_mask);
                dst[2] = extract_mask_channel(px, b_mask);
                dst[3] = if a_mask == 0 {
                    255
                } else {
                    let a = extract_mask_channel(px, a_mask);
                    if a != 0 {
                        any_nonzero_alpha = true;
                    }
                    a
                };
            }
        } else {
            for (src, dst) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
            {
                let a = src[3];
                if a != 0 {
                    any_nonzero_alpha = true;
                }
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = a;
            }
        }
    }

    // Many Windows producers (including 32bpp BI_RGB and CF_DIBV5 BI_BITFIELDS captures)
    // write all-zero alpha bytes for opaque images.
    if bpp == 32 && !any_nonzero_alpha {
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }

    Some((width, height, rgba))
}

/// Converts top-down RGBA8 pixel bytes into a bottom-up 32bpp `CF_DIB` (`BITMAPINFOHEADER`) buffer.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn rgba_to_dib(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0
        || height == 0
        || width > MAX_DIB_DIM
        || height > MAX_DIB_DIM
        || u64::from(width) * u64::from(height) > MAX_DIB_PIXELS
    {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let pixel_bytes = row_bytes.checked_mul(height as usize)?;
    if rgba.len() != pixel_bytes {
        return None;
    }
    let bi_size_image = u32::try_from(pixel_bytes).ok()?;
    let mut dib = Vec::with_capacity(40 + pixel_bytes);
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(width as i32).to_le_bytes()); // biWidth
    dib.extend_from_slice(&(height as i32).to_le_bytes()); // biHeight (>0 = bottom-up)
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&0u32.to_le_bytes()); // biCompression (BI_RGB)
    dib.extend_from_slice(&bi_size_image.to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant

    for y in (0..height as usize).rev() {
        let src_row = &rgba[y * row_bytes..(y + 1) * row_bytes];
        for px in src_row.as_chunks::<4>().0 {
            dib.push(px[2]);
            dib.push(px[1]);
            dib.push(px[0]);
            dib.push(px[3]);
        }
    }
    Some(dib)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn png_crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

#[cfg_attr(not(windows), allow(dead_code))]
fn png_adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

#[cfg_attr(not(windows), allow(dead_code))]
fn push_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut crc = png_crc32_update(0xFFFF_FFFF, &kind);
    crc = png_crc32_update(crc, data);
    out.extend_from_slice(&(crc ^ 0xFFFF_FFFF).to_be_bytes());
}

/// Encodes top-down RGBA8 pixel bytes into a valid PNG using stored (uncompressed) DEFLATE
/// zlib blocks, automatically selecting 24-bit RGB8 when all pixels are opaque to save 25%.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0
        || height == 0
        || width > MAX_DIB_DIM
        || height > MAX_DIB_DIM
        || u64::from(width) * u64::from(height) > MAX_DIB_PIXELS
    {
        return None;
    }
    let rgba_row_bytes = (width as usize).checked_mul(4)?;
    let expected = rgba_row_bytes.checked_mul(height as usize)?;
    if rgba.len() != expected {
        return None;
    }

    let opaque = rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    let (color_type, channels) = if opaque { (2u8, 3usize) } else { (6u8, 4usize) };
    let scanline_payload = (width as usize).checked_mul(channels)?;
    let raw_len = (height as usize).checked_mul(1 + scanline_payload)?;
    let mut scanlines = Vec::with_capacity(raw_len);

    if opaque {
        for row in rgba.chunks_exact(rgba_row_bytes) {
            scanlines.push(0u8); // filter None
            for px in row.as_chunks::<4>().0 {
                scanlines.push(px[0]);
                scanlines.push(px[1]);
                scanlines.push(px[2]);
            }
        }
    } else {
        for row in rgba.chunks_exact(rgba_row_bytes) {
            scanlines.push(0u8); // filter None
            scanlines.extend_from_slice(row);
        }
    }

    let num_blocks = scanlines.len().div_ceil(65_535).max(1);
    let mut zlib = Vec::with_capacity(2 + scanlines.len() + num_blocks * 5 + 4);
    zlib.push(0x78);
    zlib.push(0x01);

    let chunks: Vec<&[u8]> = if scanlines.is_empty() {
        vec![&[]]
    } else {
        scanlines.chunks(65_535).collect()
    };
    for (idx, block) in chunks.iter().enumerate() {
        let is_last = idx + 1 == chunks.len();
        zlib.push(u8::from(is_last));
        let len = block.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&png_adler32(&scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(PNG_MAGIC);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = color_type;
    push_png_chunk(&mut png, *b"IHDR", &ihdr);
    push_png_chunk(&mut png, *b"IDAT", &zlib);
    push_png_chunk(&mut png, *b"IEND", &[]);
    Some(png)
}

/// Box-average downscales top-down RGBA8 pixels to `(dst_w, dst_h)`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn downscale_rgba(
    src_w: u32,
    src_h: u32,
    src: &[u8],
    dst_w: u32,
    dst_h: u32,
) -> Option<Vec<u8>> {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let expected = (src_w as usize)
        .checked_mul(src_h as usize)?
        .checked_mul(4)?;
    if src.len() != expected {
        return None;
    }
    if src_w == dst_w && src_h == dst_h {
        return Some(src.to_vec());
    }

    let out_len = (dst_w as usize)
        .checked_mul(dst_h as usize)?
        .checked_mul(4)?;
    let mut out = vec![0u8; out_len];
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;

    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = ((dy + 1) * sh / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = ((dx + 1) * sw / dw).max(x0 + 1).min(sw);
            let mut r_sum = 0u64;
            let mut g_sum = 0u64;
            let mut b_sum = 0u64;
            let mut a_sum = 0u64;
            let mut count = 0u64;
            for sy in y0..y1 {
                let row = sy * sw * 4;
                for sx in x0..x1 {
                    let off = row + sx * 4;
                    r_sum += u64::from(src[off]);
                    g_sum += u64::from(src[off + 1]);
                    b_sum += u64::from(src[off + 2]);
                    a_sum += u64::from(src[off + 3]);
                    count += 1;
                }
            }
            let dst_off = (dy * dw + dx) * 4;
            out[dst_off] = (r_sum / count) as u8;
            out[dst_off + 1] = (g_sum / count) as u8;
            out[dst_off + 2] = (b_sum / count) as u8;
            out[dst_off + 3] = (a_sum / count) as u8;
        }
    }
    Some(out)
}

/// Encodes RGBA8 pixels into a PNG guaranteed to fit within `max_bytes` (downscaling
/// proportionally only when the stored-zlib PNG exceeds `max_bytes`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn encode_png_rgba_capped(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let png = encode_png_rgba(width, height, rgba)?;
    if png.len() <= max_bytes {
        return Some(png);
    }
    let ratio = (max_bytes.saturating_sub(4096) as f64 / png.len() as f64).sqrt();
    if !ratio.is_finite() || ratio <= 0.0 {
        return None;
    }
    let mut cur_w = ((f64::from(width) * ratio).floor() as u32).max(1);
    let mut cur_h = ((f64::from(height) * ratio).floor() as u32).max(1);
    for _ in 0..4 {
        let scaled = downscale_rgba(width, height, rgba, cur_w, cur_h)?;
        let candidate = encode_png_rgba(cur_w, cur_h, &scaled)?;
        if candidate.len() <= max_bytes {
            return Some(candidate);
        }
        cur_w = (cur_w * 9 / 10).max(1);
        cur_h = (cur_h * 9 / 10).max(1);
    }
    None
}

#[cfg_attr(not(windows), allow(dead_code))]
fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = u32::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Downscales `rgba` proportionally to fit within `max_side x max_side` (default `128px`)
/// and returns a `data:image/png;base64,...` thumbnail URI.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn make_png_thumbnail_data_uri(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_side: u32,
) -> Option<String> {
    if width == 0 || height == 0 || max_side == 0 {
        return None;
    }
    let (tw, th) = if width <= max_side && height <= max_side {
        (width, height)
    } else if width >= height {
        let th = ((u64::from(height) * u64::from(max_side)) / u64::from(width)).max(1) as u32;
        (max_side, th)
    } else {
        let tw = ((u64::from(width) * u64::from(max_side)) / u64::from(height)).max(1) as u32;
        (tw, max_side)
    };
    let thumb_rgba = downscale_rgba(width, height, rgba, tw, th)?;
    let png = encode_png_rgba(tw, th, &thumb_rgba)?;
    Some(format!("data:image/png;base64,{}", base64_encode(&png)))
}

/// Safely parses a `CF_HDROP` (`DROPFILES` + double-NUL UTF-16 or ANSI path list) buffer
/// with strict bounds checks and without invoking Shell APIs that could hydrate cloud files.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn parse_cf_hdrop_bytes(data: &[u8]) -> Option<Vec<String>> {
    if data.len() < 20 {
        return None;
    }
    let p_files = u32::from_le_bytes(data[0..4].try_into().ok()?) as usize;
    let f_wide = u32::from_le_bytes(data[16..20].try_into().ok()?) != 0;
    if p_files < 20 || p_files >= data.len() {
        return None;
    }

    let payload = &data[p_files..];
    let mut paths = Vec::new();
    let mut seen = HashSet::new();

    if f_wide {
        let mut current = Vec::new();
        for pair in payload.as_chunks::<2>().0 {
            let unit = u16::from_le_bytes([pair[0], pair[1]]);
            if unit == 0 {
                if current.is_empty() {
                    break;
                }
                let decoded = String::from_utf16_lossy(&current);
                let trimmed = decoded.trim();
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    paths.push(trimmed.to_string());
                    if paths.len() >= MAX_HDROP_FILES {
                        break;
                    }
                }
                current.clear();
            } else {
                current.push(unit);
            }
        }
    } else {
        let mut start = 0usize;
        for (idx, &byte) in payload.iter().enumerate() {
            if byte == 0 {
                if idx == start {
                    break;
                }
                let decoded = String::from_utf8_lossy(&payload[start..idx]);
                let trimmed = decoded.trim();
                if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                    paths.push(trimmed.to_string());
                    if paths.len() >= MAX_HDROP_FILES {
                        break;
                    }
                }
                start = idx + 1;
            }
        }
    }

    (!paths.is_empty()).then_some(paths)
}

/// Builds a `CF_HDROP` (`DROPFILES` + double-NUL UTF-16 path list) payload from `paths`.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn build_cf_hdrop_bytes(paths: &[String]) -> Option<Vec<u8>> {
    let mut units = Vec::new();
    let mut count = 0usize;
    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            continue;
        }
        units.extend(trimmed.encode_utf16());
        units.push(0);
        count += 1;
        if count >= MAX_HDROP_FILES {
            break;
        }
    }
    if count == 0 {
        return None;
    }
    units.push(0); // double-NUL terminator

    let mut out = Vec::with_capacity(20 + units.len() * 2);
    out.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0u32.to_le_bytes()); // fNC
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide = TRUE
    for unit in units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    Some(out)
}

/// Policy decision for handling a background `WM_CLIPBOARDUPDATE` event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundClipboardAction {
    /// Do not call `OpenClipboard` or `GetClipboardData`; only record sequence/lock-free sensitivity.
    SkipOpenClipboard,
    /// Clipboard is owned by a remote-desktop bridge (e.g. `rdpclip.exe` / `CLIPBRDWNDCLASS`);
    /// skip eager background `GetClipboardData` so RDP delayed rendering never deadlocks.
    SkipRemoteDelayedRender,
    /// Safe to acquire `OpenClipboard` once and capture clipboard content.
    CaptureSingleOpen,
}

/// Normalizes a Windows process name or path to a lowercase stem without any path prefix or `.exe` suffix.
pub fn normalize_clipboard_app_name(raw: &str) -> Option<String> {
    let stem = raw
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(raw)
        .trim()
        .to_ascii_lowercase();
    let bare = stem.strip_suffix(".exe").unwrap_or(&stem).trim();
    if bare.is_empty() {
        None
    } else {
        Some(bare.to_string())
    }
}

/// Normalizes and deduplicates a list of user-configured ignored Windows process names, preserving order.
pub fn normalize_clipboard_ignored_apps<I, S>(apps: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for app in apps {
        if let Some(norm) = normalize_clipboard_app_name(app.as_ref())
            && seen.insert(norm.clone())
        {
            out.push(norm);
        }
    }
    out
}

/// Returns `true` when the clipboard owner process matches any user-configured ignored app name.
pub fn is_ignored_clipboard_app(owner_process: Option<&str>, ignored_apps: &[String]) -> bool {
    let Some(owner) = owner_process.and_then(normalize_clipboard_app_name) else {
        return false;
    };
    ignored_apps
        .iter()
        .filter_map(|entry| normalize_clipboard_app_name(entry))
        .any(|ignored| ignored == owner)
}

/// Returns `true` when the clipboard owner process name or Win32 window class identifies a
/// remote-desktop / VM clipboard bridge using synchronous delayed rendering.
pub fn is_remote_clipboard_bridge(
    owner_process: Option<&str>,
    owner_window_class: Option<&str>,
) -> bool {
    if let Some(cls) = owner_window_class {
        let lower_cls = cls.trim().to_ascii_lowercase();
        if lower_cls == "clipbrdwndclass" || lower_cls == "rdpclip" {
            return true;
        }
    }
    let Some(bare) = owner_process.and_then(normalize_clipboard_app_name) else {
        return false;
    };
    matches!(
        bare.as_str(),
        "rdpclip"
            | "mstsc"
            | "msrdc"
            | "clipsvr"
            | "spice-vdagent"
            | "vmtoolsd"
            | "vboxtray"
            | "prl_cc"
            | "pcoip_client"
            | "wfica32"
            | "todesk"
            | "sunloginclient"
    )
}

/// Decides how a background `WM_CLIPBOARDUPDATE` handler should interact with the Windows clipboard.
pub fn decide_background_clipboard_action(
    clipboard_enabled: bool,
    _selection_enabled: bool,
    lockfree_sensitive: bool,
    owner_process: Option<&str>,
    owner_window_class: Option<&str>,
    _is_remote_session: bool,
    ignored_apps: &[String],
) -> BackgroundClipboardAction {
    if !clipboard_enabled
        || lockfree_sensitive
        || is_ignored_clipboard_app(owner_process, ignored_apps)
    {
        return BackgroundClipboardAction::SkipOpenClipboard;
    }
    if is_remote_clipboard_bridge(owner_process, owner_window_class) {
        return BackgroundClipboardAction::SkipRemoteDelayedRender;
    }
    BackgroundClipboardAction::CaptureSingleOpen
}

/// Coalesces rapid clipboard sequence bursts for debounced background processing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ClipboardUpdateCoalescer {
    pending_seq: Option<u32>,
    last_processed_seq: Option<u32>,
}

impl ClipboardUpdateCoalescer {
    /// Records an incoming `WM_CLIPBOARDUPDATE` sequence number and returns `true` when
    /// a debounce timer should be (re-)armed.
    pub fn on_update(&mut self, seq: u32) -> bool {
        if self.last_processed_seq == Some(seq) {
            return false;
        }
        self.pending_seq = Some(seq);
        true
    }

    /// Consumes the latest pending sequence when the debounce timer fires, returning `Some(seq)`
    /// only if it has not already been processed.
    pub fn take_ready(&mut self, current_seq: u32) -> Option<u32> {
        let _ = self.pending_seq.take();
        if self.last_processed_seq == Some(current_seq) {
            return None;
        }
        self.last_processed_seq = Some(current_seq);
        Some(current_seq)
    }

    /// Marks an internal self-write sequence as already handled so no timer/capture runs.
    pub fn mark_ignored(&mut self, seq: u32) {
        self.pending_seq = None;
        self.last_processed_seq = Some(seq);
    }
}

#[cfg(any(windows, test))]
const MAX_RICH_SELECTION_PNG_BYTES: usize = 32 * 1024 * 1024;

#[cfg(any(windows, test))]
fn mixed_formats(
    clips: &[ClipboardHistoryItem],
    read_png: impl Fn(&ClipboardHistoryItem) -> Result<Vec<u8>>,
) -> Result<(String, String)> {
    let mut fragment = String::new();
    let mut plain = Vec::new();
    let mut total_png_bytes = 0usize;
    for (index, clip) in clips.iter().enumerate() {
        if index != 0 {
            fragment.push_str("<br>");
        }
        if clip.kind == "image" {
            let png = read_png(clip)?;
            total_png_bytes = total_png_bytes.saturating_add(png.len());
            if total_png_bytes > MAX_RICH_SELECTION_PNG_BYTES {
                anyhow::bail!("mixed clipboard selection exceeds maximum image size budget");
            }
            fragment.push_str(&format!(
                "<img src='data:image/png;base64,{}'>",
                base64_encode(&png)
            ));
        } else {
            let text = if clip.paths.is_empty() {
                clip.text
                    .as_ref()
                    .or(clip.file_path.as_ref())
                    .context("missing clipboard text")?
                    .clone()
            } else {
                clip.paths.join("\r\n")
            };
            fragment.push_str(
                &text
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace("\r\n", "\n")
                    .replace('\n', "<br>"),
            );
            plain.push(text);
        }
    }
    // CF_HTML offsets count UTF-8 bytes from the start of the fixed-width header.
    let header = |start: usize, end: usize, first: usize, last: usize| {
        format!(
            "Version:1.0\r\nStartHTML:{start:010}\r\nEndHTML:{end:010}\r\nStartFragment:{first:010}\r\nEndFragment:{last:010}\r\n"
        )
    };
    let prefix = "<html><body><!--StartFragment-->";
    let suffix = "<!--EndFragment--></body></html>";
    let start = header(0, 0, 0, 0).len();
    let first = start + prefix.len();
    let last = first + fragment.len();
    let offsets = header(start, last + suffix.len(), first, last);
    Ok((
        format!("{offsets}{prefix}{fragment}{suffix}\0"),
        plain.join("\r\n"),
    ))
}

#[cfg(windows)]
mod win32 {
    use super::{
        BackgroundClipboardAction, ClipboardHistoryItem, MAX_DIB_DIM, MAX_DIB_PIXELS,
        MAX_IMAGE_PNG_BYTES, PNG_MAGIC, THUMBNAIL_MAX_SIDE, build_cf_hdrop_bytes,
        decide_background_clipboard_action, default_lumen_data_dir, dib_to_rgba,
        encode_png_rgba_capped, make_png_thumbnail_data_uri, parse_cf_hdrop_bytes,
        record_internal_clipboard_seq, rgba_to_dib,
    };
    use anyhow::{Context, Result, bail};
    use std::ffi::OsStr;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::path::PathBuf;
    use windows::Win32::Foundation::{
        CloseHandle, GlobalFree, HANDLE, HGLOBAL, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
    };
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        WICConvertBitmapSource, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
        GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows::Win32::System::Ole::{CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetSystemMetrics, GetWindowThreadProcessId, SM_REMOTESESSION,
    };
    use windows_core::{PCWSTR, PWSTR};

    const MAX_READ_UTF16_UNITS: usize = 1024 * 1024;
    const MAX_READ_DIB_BYTES: usize = 64 * 1024 * 1024;
    const MAX_READ_HDROP_BYTES: usize = 4 * 1024 * 1024;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

    /// Safe snapshot of supported clipboard formats captured from the Windows clipboard.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum CapturedClipboardPayload {
        Text(String),
        Image {
            png_bytes: Vec<u8>,
            thumbnail_data_uri: Option<String>,
        },
        Files(Vec<String>),
    }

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

    struct ComGuard(bool);

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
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

    fn read_clipboard_text_while_open() -> Option<String> {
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
        let text = String::from_utf16_lossy(&units);
        (!text.is_empty()).then_some(text)
    }

    fn read_clipboard_hglobal_bytes(fmt: u32, max_bytes: usize) -> Option<Vec<u8>> {
        if unsafe { IsClipboardFormatAvailable(fmt) }.is_err() {
            return None;
        }
        let handle = unsafe { GetClipboardData(fmt) }.ok()?;
        let hmem = HGLOBAL(handle.0);
        let size_bytes = unsafe { GlobalSize(hmem) };
        if size_bytes == 0 || size_bytes > max_bytes {
            return None;
        }
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            return None;
        }
        let _lock_guard = GlobalLockGuard(hmem);
        let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size_bytes) };
        Some(slice.to_vec())
    }

    /// Reads `CF_UNICODETEXT` from the Windows clipboard only if it carries no sensitive markers.
    pub fn read_clipboard_text_if_safe() -> Option<String> {
        let seq_before = unsafe { GetClipboardSequenceNumber() };
        if unsafe { OpenClipboard(None) }.is_err() {
            return None;
        }
        let guard = ClipboardGuard;

        if is_sensitive_while_clipboard_open() {
            return None;
        }
        let text = read_clipboard_text_while_open();
        drop(guard);

        if unsafe { GetClipboardSequenceNumber() } != seq_before {
            return None;
        }
        text
    }

    enum RawClipboardCapture {
        Text(String),
        Png(Vec<u8>),
        Dib(Vec<u8>),
        Hdrop(Vec<u8>),
    }

    /// Result of inspecting the clipboard during a debounced background `WM_CLIPBOARDUPDATE`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct BackgroundClipboardCapture {
        pub sensitive: bool,
        pub payload: Option<CapturedClipboardPayload>,
        pub skipped_for_remote_bridge: bool,
    }

    struct ProcessHandleGuard(HANDLE);

    impl Drop for ProcessHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn is_current_clipboard_sensitive_lockfree() -> bool {
        let exclude = register_format("ExcludeClipboardContentFromMonitorProcessing");
        if is_format_available(exclude) {
            return true;
        }
        let viewer_ignore = register_format("Clipboard Viewer Ignore");
        is_format_available(viewer_ignore)
    }

    fn current_clipboard_owner_info() -> (Option<String>, Option<String>) {
        let Ok(owner_hwnd) = (unsafe { GetClipboardOwner() }) else {
            return (None, None);
        };
        if owner_hwnd.0.is_null() {
            return (None, None);
        }

        let mut class_buf = [0u16; 128];
        let class_len = unsafe { GetClassNameW(owner_hwnd, &mut class_buf) };
        let owner_class = if class_len > 0 {
            let s = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            None
        };

        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(owner_hwnd, Some(&mut pid));
        }
        let owner_process = if pid != 0
            && let Ok(handle) =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        {
            let _guard = ProcessHandleGuard(handle);
            let mut buf = [0u16; 512];
            let mut size = buf.len() as u32;
            if unsafe {
                QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_FORMAT(0),
                    PWSTR(buf.as_mut_ptr()),
                    &mut size,
                )
            }
            .is_ok()
            {
                let path = String::from_utf16_lossy(&buf[..size as usize]);
                let trimmed = path.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            } else {
                None
            }
        } else {
            None
        };

        (owner_process, owner_class)
    }

    /// Inspects and optionally captures the clipboard for a debounced background `WM_CLIPBOARDUPDATE`:
    /// - Performs zero `OpenClipboard` calls when `clipboard_enabled == false`, lock-free sensitive
    ///   markers are present, or the clipboard is owned by a remote desktop bridge (`rdpclip.exe`).
    /// - Acquires `OpenClipboard` at most once when capturing, checking `CanIncludeInClipboardHistory`
    ///   and reading payload inside the same short critical section.
    pub fn capture_clipboard_for_background_update(
        clipboard_enabled: bool,
        selection_enabled: bool,
        ignored_apps: &[String],
    ) -> BackgroundClipboardCapture {
        let lockfree_sensitive = is_current_clipboard_sensitive_lockfree();
        let (owner_process, owner_class) = if clipboard_enabled && !lockfree_sensitive {
            current_clipboard_owner_info()
        } else {
            (None, None)
        };
        let is_remote_session = unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 };

        match decide_background_clipboard_action(
            clipboard_enabled,
            selection_enabled,
            lockfree_sensitive,
            owner_process.as_deref(),
            owner_class.as_deref(),
            is_remote_session,
            ignored_apps,
        ) {
            BackgroundClipboardAction::SkipOpenClipboard => BackgroundClipboardCapture {
                sensitive: lockfree_sensitive,
                payload: None,
                skipped_for_remote_bridge: false,
            },
            BackgroundClipboardAction::SkipRemoteDelayedRender => BackgroundClipboardCapture {
                sensitive: false,
                payload: None,
                skipped_for_remote_bridge: true,
            },
            BackgroundClipboardAction::CaptureSingleOpen => {
                let seq_before = unsafe { GetClipboardSequenceNumber() };
                if unsafe { OpenClipboard(None) }.is_err() {
                    return BackgroundClipboardCapture {
                        sensitive: false,
                        payload: None,
                        skipped_for_remote_bridge: false,
                    };
                }
                let guard = ClipboardGuard;

                if is_sensitive_while_clipboard_open() {
                    return BackgroundClipboardCapture {
                        sensitive: true,
                        payload: None,
                        skipped_for_remote_bridge: false,
                    };
                }

                let png_format = register_format("PNG");
                let raw = if let Some(hdrop) =
                    read_clipboard_hglobal_bytes(u32::from(CF_HDROP.0), MAX_READ_HDROP_BYTES)
                {
                    Some(RawClipboardCapture::Hdrop(hdrop))
                } else if let Some(text) =
                    read_clipboard_text_while_open().filter(|s| !s.trim().is_empty())
                {
                    Some(RawClipboardCapture::Text(text))
                } else if let Some(png) = (png_format != 0)
                    .then(|| read_clipboard_hglobal_bytes(png_format, MAX_IMAGE_PNG_BYTES))
                    .flatten()
                    .filter(|bytes| bytes.starts_with(PNG_MAGIC))
                {
                    Some(RawClipboardCapture::Png(png))
                } else if let Some(dibv5) =
                    read_clipboard_hglobal_bytes(u32::from(CF_DIBV5.0), MAX_READ_DIB_BYTES)
                {
                    Some(RawClipboardCapture::Dib(dibv5))
                } else {
                    read_clipboard_hglobal_bytes(u32::from(CF_DIB.0), MAX_READ_DIB_BYTES)
                        .map(RawClipboardCapture::Dib)
                };

                drop(guard);

                if unsafe { GetClipboardSequenceNumber() } != seq_before {
                    return BackgroundClipboardCapture {
                        sensitive: false,
                        payload: None,
                        skipped_for_remote_bridge: false,
                    };
                }

                let payload = match raw {
                    Some(RawClipboardCapture::Text(text)) => {
                        Some(CapturedClipboardPayload::Text(text))
                    }
                    Some(RawClipboardCapture::Hdrop(bytes)) => {
                        parse_cf_hdrop_bytes(&bytes).map(CapturedClipboardPayload::Files)
                    }
                    Some(RawClipboardCapture::Png(png_bytes)) => {
                        let thumbnail_data_uri = decode_png_to_rgba_wic(&png_bytes).ok().and_then(
                            |(width, height, rgba)| {
                                make_png_thumbnail_data_uri(
                                    width,
                                    height,
                                    &rgba,
                                    THUMBNAIL_MAX_SIDE,
                                )
                            },
                        );
                        Some(CapturedClipboardPayload::Image {
                            png_bytes,
                            thumbnail_data_uri,
                        })
                    }
                    Some(RawClipboardCapture::Dib(dib)) => {
                        dib_to_rgba(&dib).and_then(|(width, height, rgba)| {
                            let png_bytes =
                                encode_png_rgba_capped(width, height, &rgba, MAX_IMAGE_PNG_BYTES)?;
                            let thumbnail_data_uri = make_png_thumbnail_data_uri(
                                width,
                                height,
                                &rgba,
                                THUMBNAIL_MAX_SIDE,
                            );
                            Some(CapturedClipboardPayload::Image {
                                png_bytes,
                                thumbnail_data_uri,
                            })
                        })
                    }
                    None => None,
                };
                BackgroundClipboardCapture {
                    sensitive: false,
                    payload,
                    skipped_for_remote_bridge: false,
                }
            }
        }
    }

    fn write_clipboard_bytes_with_seq(format: u32, bytes: &[u8]) -> Result<u32> {
        write_formats(&[(format, bytes)])
    }

    fn write_formats(formats: &[(u32, &[u8])]) -> Result<u32> {
        unsafe { OpenClipboard(None) }.context("OpenClipboard failed")?;
        let guard = ClipboardGuard;
        unsafe { EmptyClipboard() }.context("EmptyClipboard failed")?;
        for &(format, bytes) in formats {
            set_format(format, bytes)?;
        }
        // OS owns `hmem` after SetClipboardData succeeds; close before reading sequence number.
        drop(guard);
        let seq = unsafe { GetClipboardSequenceNumber() };
        record_internal_clipboard_seq(seq);
        Ok(seq)
    }

    fn set_format(format: u32, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            bail!("clipboard payload cannot be empty");
        }
        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }
            .context("GlobalAlloc failed for clipboard payload")?;
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            bail!("GlobalLock failed for clipboard payload");
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(hmem);
        }

        if let Err(err) = unsafe { SetClipboardData(format, Some(HANDLE(hmem.0))) } {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("SetClipboardData failed");
        }

        Ok(())
    }

    /// Writes `text` as `CF_UNICODETEXT` to the Windows clipboard and returns the new
    /// clipboard sequence number while marking it as an internal write.
    pub fn write_clipboard_text_with_seq(text: &str) -> Result<u32> {
        let wide = to_wide_null(text);
        let byte_len = wide
            .len()
            .checked_mul(std::mem::size_of::<u16>())
            .context("clipboard text too large")?;
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), byte_len) };
        write_clipboard_bytes_with_seq(u32::from(CF_UNICODETEXT.0), bytes)
    }

    fn decode_png_to_rgba_wic(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let _com = if hr == S_OK || hr == S_FALSE {
            ComGuard(true)
        } else if hr == RPC_E_CHANGED_MODE {
            ComGuard(false)
        } else {
            bail!("CoInitializeEx failed: {hr:?}");
        };

        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .context("CoCreateInstance(CLSID_WICImagingFactory) failed")?;
        let stream = unsafe { SHCreateMemStream(Some(png_bytes)) }
            .context("SHCreateMemStream failed for PNG payload")?;
        let decoder = unsafe {
            factory.CreateDecoderFromStream(
                &stream,
                core::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )
        }
        .context("WIC CreateDecoderFromStream failed")?;
        let frame = unsafe { decoder.GetFrame(0) }.context("WIC GetFrame(0) failed")?;
        let converted = unsafe { WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &frame) }
            .context("WICConvertBitmapSource failed")?;
        let (mut width, mut height) = (0u32, 0u32);
        unsafe { converted.GetSize(&mut width, &mut height) }.context("WIC GetSize failed")?;
        if width == 0
            || height == 0
            || width > MAX_DIB_DIM
            || height > MAX_DIB_DIM
            || u64::from(width) * u64::from(height) > MAX_DIB_PIXELS
        {
            bail!("decoded PNG dimensions out of bounds: {width}x{height}");
        }
        let stride = width
            .checked_mul(4)
            .context("decoded PNG stride overflow")?;
        let buf_len = (stride as usize)
            .checked_mul(height as usize)
            .context("decoded PNG buffer overflow")?;
        let mut rgba = vec![0u8; buf_len];
        unsafe { converted.CopyPixels(core::ptr::null(), stride, &mut rgba) }
            .context("WIC CopyPixels failed")?;
        Ok((width, height, rgba))
    }

    fn is_windows_cloud_placeholder_attrs(attrs: u32) -> bool {
        (attrs
            & (FILE_ATTRIBUTE_REPARSE_POINT
                | FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
            != 0
    }

    fn read_clip_png(item: &ClipboardHistoryItem) -> Result<Vec<u8>> {
        let path = item
            .file_path
            .as_deref()
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                default_lumen_data_dir()
                    .join("clipboard-media")
                    .join(format!("{}.png", item.id))
            });
        let meta = fs::symlink_metadata(&path)
            .with_context(|| format!("clipboard media missing at {}", path.display()))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("clipboard media is not a regular file: {}", path.display());
        }
        if is_windows_cloud_placeholder_attrs(meta.file_attributes()) {
            bail!(
                "refusing to read cloud placeholder clipboard media: {}",
                path.display()
            );
        }
        if meta.len() == 0 || meta.len() > MAX_IMAGE_PNG_BYTES as u64 {
            bail!(
                "clipboard media size out of bounds ({} bytes): {}",
                meta.len(),
                path.display()
            );
        }
        let png_bytes = fs::read(&path)
            .with_context(|| format!("failed to read clipboard media at {}", path.display()))?;
        if png_bytes.len() > MAX_IMAGE_PNG_BYTES || !png_bytes.starts_with(PNG_MAGIC) {
            bail!("clipboard media is not a valid PNG: {}", path.display());
        }
        Ok(png_bytes)
    }

    pub fn write_mixed_selection(clips: &[ClipboardHistoryItem]) -> Result<u32> {
        let (html, plain) = super::mixed_formats(clips, read_clip_png)?;
        let format = register_format("HTML Format");
        if format == 0 {
            bail!("could not register HTML Format");
        }
        let wide = to_wide_null(&plain);
        let text = unsafe {
            std::slice::from_raw_parts(
                wide.as_ptr().cast::<u8>(),
                std::mem::size_of_val(wide.as_slice()),
            )
        };
        write_formats(&[
            (format, html.as_bytes()),
            (u32::from(CF_UNICODETEXT.0), text),
        ])
    }

    /// Restores a [`ClipboardHistoryItem`] (`"text"`, `"image"`, or `"files"`) onto the
    /// Windows clipboard and records the internal sequence number to prevent self-reingestion.
    pub fn restore_clipboard_item_with_seq(item: &ClipboardHistoryItem) -> Result<u32> {
        match item.kind.as_str() {
            "text" => {
                let text = item
                    .text
                    .as_deref()
                    .context("clipboard text item is empty")?;
                write_clipboard_text_with_seq(text)
            }
            "image" => {
                let png_bytes = read_clip_png(item)?;
                let (width, height, rgba) = decode_png_to_rgba_wic(&png_bytes)?;
                let dib = rgba_to_dib(width, height, &rgba)
                    .context("failed to convert PNG pixels to CF_DIB")?;
                write_clipboard_bytes_with_seq(u32::from(CF_DIB.0), &dib)
            }
            "files" => {
                let owned_fallback;
                let paths: &[String] = if !item.paths.is_empty() {
                    &item.paths
                } else if let Some(single) = &item.file_path {
                    owned_fallback = [single.clone()];
                    &owned_fallback
                } else {
                    bail!("clipboard files item has no paths");
                };
                let hdrop = build_cf_hdrop_bytes(paths)
                    .context("clipboard files item has no valid paths")?;
                write_clipboard_bytes_with_seq(u32::from(CF_HDROP.0), &hdrop)
            }
            other => bail!("unsupported clipboard item kind: {other}"),
        }
    }
}

#[cfg(windows)]
pub use win32::{
    BackgroundClipboardCapture, CapturedClipboardPayload, capture_clipboard_for_background_update,
    is_current_clipboard_sensitive, read_clipboard_text_if_safe, restore_clipboard_item_with_seq,
    write_clipboard_text_with_seq, write_mixed_selection,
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

    fn make_dib_v3_24bpp(width: u32, height: i32, rows_bgr: &[Vec<[u8; 3]>]) -> Vec<u8> {
        let abs_h = height.unsigned_abs() as usize;
        assert_eq!(rows_bgr.len(), abs_h);
        let row_bytes = width as usize * 3;
        let stride = (row_bytes + 3) & !3;
        let mut dib = Vec::with_capacity(40 + stride * abs_h);
        dib.extend_from_slice(&40u32.to_le_bytes());
        dib.extend_from_slice(&(width as i32).to_le_bytes());
        dib.extend_from_slice(&height.to_le_bytes());
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&24u16.to_le_bytes());
        dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        dib.extend_from_slice(&((stride * abs_h) as u32).to_le_bytes());
        dib.extend_from_slice(&[0u8; 16]);
        for row in rows_bgr {
            assert_eq!(row.len(), width as usize);
            for px in row {
                dib.extend_from_slice(px);
            }
            dib.resize(dib.len() + (stride - row_bytes), 0);
        }
        dib
    }

    fn make_dib_v5_bitfields(
        width: u32,
        height: i32,
        masks: [u32; 4],
        pixels_le: &[u32],
    ) -> Vec<u8> {
        let mut dib = vec![0u8; 124 + pixels_le.len() * 4];
        dib[0..4].copy_from_slice(&124u32.to_le_bytes());
        dib[4..8].copy_from_slice(&(width as i32).to_le_bytes());
        dib[8..12].copy_from_slice(&height.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        dib[20..24].copy_from_slice(&((pixels_le.len() * 4) as u32).to_le_bytes());
        dib[40..44].copy_from_slice(&masks[0].to_le_bytes());
        dib[44..48].copy_from_slice(&masks[1].to_le_bytes());
        dib[48..52].copy_from_slice(&masks[2].to_le_bytes());
        dib[52..56].copy_from_slice(&masks[3].to_le_bytes());
        let mut off = 124;
        for px in pixels_le {
            dib[off..off + 4].copy_from_slice(&px.to_le_bytes());
            off += 4;
        }
        dib
    }

    fn parse_png_ihdr(png: &[u8]) -> Option<(u32, u32, u8, u8)> {
        if !png.starts_with(PNG_MAGIC) || png.len() < 33 {
            return None;
        }
        if &png[12..16] != b"IHDR" {
            return None;
        }
        let w = u32::from_be_bytes(png[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(png[20..24].try_into().ok()?);
        Some((w, h, png[24], png[25]))
    }

    #[test]
    fn dib_to_rgba_handles_24bpp_bottom_up_and_top_down_with_stride_padding() {
        // 3x2 image requires 9 bytes + 3 padding bytes = 12-byte stride.
        // Bottom-up DIB stores bottom row first.
        let top_row = vec![[10, 20, 30], [40, 50, 60], [70, 80, 90]]; // BGR
        let bot_row = vec![[1, 2, 3], [4, 5, 6], [7, 8, 9]]; // BGR

        let bottom_up = make_dib_v3_24bpp(3, 2, &[bot_row.clone(), top_row.clone()]);
        let (w, h, rgba_bu) = dib_to_rgba(&bottom_up).expect("decode bottom-up 24bpp");
        assert_eq!((w, h), (3, 2));
        // Top-left pixel is BGR [10, 20, 30] -> RGBA [30, 20, 10, 255]
        assert_eq!(&rgba_bu[0..4], &[30, 20, 10, 255]);
        // Bottom-right pixel is BGR [7, 8, 9] -> RGBA [9, 8, 7, 255]
        assert_eq!(&rgba_bu[20..24], &[9, 8, 7, 255]);

        let top_down = make_dib_v3_24bpp(3, -2, &[top_row, bot_row]);
        let (_, _, rgba_td) = dib_to_rgba(&top_down).expect("decode top-down 24bpp");
        assert_eq!(rgba_bu, rgba_td);
    }

    #[test]
    fn dib_to_rgba_handles_32bpp_bi_rgb_bgrx_and_dibv5_bitfields() {
        // 32bpp BI_RGB with all-zero alpha (BGRX) must promote alpha to 255.
        let mut bgrx = vec![0u8; 40 + 8];
        bgrx[0..4].copy_from_slice(&40u32.to_le_bytes());
        bgrx[4..8].copy_from_slice(&2i32.to_le_bytes());
        bgrx[8..12].copy_from_slice(&(-1i32).to_le_bytes()); // top-down 2x1
        bgrx[12..14].copy_from_slice(&1u16.to_le_bytes());
        bgrx[14..16].copy_from_slice(&32u16.to_le_bytes());
        bgrx[40..44].copy_from_slice(&[11, 22, 33, 0]);
        bgrx[44..48].copy_from_slice(&[44, 55, 66, 0]);
        let (w, h, rgba) = dib_to_rgba(&bgrx).expect("decode BGRX");
        assert_eq!((w, h), (2, 1));
        assert_eq!(rgba, vec![33, 22, 11, 255, 66, 55, 44, 255]);

        // DIBv5 BI_BITFIELDS top-down with custom masks & alpha channel.
        let dibv5 = make_dib_v5_bitfields(
            2,
            -1,
            [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
            &[0x80_AA_BB_CC, 0xFF_11_22_33],
        );
        let (w5, h5, rgba5) = dib_to_rgba(&dibv5).expect("decode DIBv5");
        assert_eq!((w5, h5), (2, 1));
        assert_eq!(rgba5, vec![0xAA, 0xBB, 0xCC, 0x80, 0x11, 0x22, 0x33, 0xFF]);

        // 32bpp BI_BITFIELDS (CF_DIBV5) with all-zero alpha channel must decode opaque (alpha=255),
        // not invisible transparent pixels.
        let opaque_dibv5 = make_dib_v5_bitfields(
            2,
            -1,
            [0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000],
            &[0x00_AA_BB_CC, 0x00_11_22_33],
        );
        let (ow, oh, orgba) = dib_to_rgba(&opaque_dibv5).expect("decode opaque DIBv5");
        assert_eq!((ow, oh), (2, 1));
        assert_eq!(orgba, vec![0xAA, 0xBB, 0xCC, 0xFF, 0x11, 0x22, 0x33, 0xFF]);

        assert_eq!(THUMBNAIL_MAX_SIDE, 320);
        assert!(is_previewable_image_path(Path::new(r"C:\shot.PNG")));
        assert!(is_previewable_image_path(Path::new("photo.webp")));
        assert!(!is_previewable_image_path(Path::new("notes.txt")));

        // Round-trip RGBA -> CF_DIB -> RGBA preserves pixels and alpha.
        let rt_dib = rgba_to_dib(2, 1, &rgba5).expect("encode CF_DIB");
        let (rw, rh, rt_rgba) = dib_to_rgba(&rt_dib).expect("round-trip CF_DIB");
        assert_eq!((rw, rh), (2, 1));
        assert_eq!(rt_rgba, rgba5);

        // Reject truncated / zero-dimension / unsupported DIB headers.
        assert!(dib_to_rgba(&bgrx[..39]).is_none());
        assert!(dib_to_rgba(&bgrx[..47]).is_none());
    }

    #[test]
    fn png_encoder_and_thumbnail_downscaler_produce_valid_png_and_data_uri() {
        let w = 400u32;
        let h = 200u32;
        let mut opaque_rgba = vec![0u8; (w * h * 4) as usize];
        for px in opaque_rgba.as_chunks_mut::<4>().0 {
            px[0] = 0x20;
            px[1] = 0x80;
            px[2] = 0xE0;
            px[3] = 255;
        }
        let png = encode_png_rgba(w, h, &opaque_rgba).expect("encode opaque png");
        assert_eq!(parse_png_ihdr(&png), Some((400, 200, 8, 2))); // color_type 2 = RGB8

        let thumb_uri = make_png_thumbnail_data_uri(w, h, &opaque_rgba, THUMBNAIL_MAX_SIDE)
            .expect("thumbnail uri");
        assert!(thumb_uri.starts_with("data:image/png;base64,"));
        let b64 = thumb_uri.trim_start_matches("data:image/png;base64,");
        assert!(!b64.is_empty());

        // Translucent pixel forces RGBA8 (color_type 6).
        let mut alpha_rgba = vec![10, 20, 30, 255, 40, 50, 60, 128];
        let alpha_png = encode_png_rgba(2, 1, &alpha_rgba).expect("encode alpha png");
        assert_eq!(parse_png_ihdr(&alpha_png), Some((2, 1, 8, 6)));

        // Capped PNG encoder enforces tight byte limits cleanly by downscaling.
        alpha_rgba.resize(300 * 200 * 4, 200);
        let capped = encode_png_rgba_capped(300, 200, &alpha_rgba, 32 * 1024).expect("capped png");
        assert!(capped.len() <= 32 * 1024);
        assert!(capped.starts_with(PNG_MAGIC));
    }

    #[test]
    fn mixed_clipboard_preserves_image_and_unicode_fragment_offsets() {
        let path = unique_temp_path("mixed");
        let mut store = ClipboardHistoryStore::load(&path, 20).unwrap();
        let png = encode_png_rgba(2, 2, &[255u8; 16]).unwrap();
        let first = store.record_text("前<&", 1).unwrap();
        let image = store.record_image(&png, None, None, 2).unwrap();
        let last = store.record_text("后", 3).unwrap();
        let (html, plain) = mixed_formats(&[first, image, last], |item| {
            Ok(fs::read(item.file_path.as_ref().unwrap())?)
        })
        .unwrap();
        let offset = |key: &str| {
            html.split_once(key).unwrap().1[..10]
                .parse::<usize>()
                .unwrap()
        };
        assert_eq!(
            &html[offset("StartFragment:")..offset("EndFragment:")],
            format!(
                "前&lt;&amp;<br><img src='data:image/png;base64,{}'><br>后",
                base64_encode(&png)
            )
        );
        assert_eq!(plain, "前<&\r\n后");
        store.clear_unpinned();
    }

    #[test]
    fn mixed_clipboard_rejects_images_exceeding_byte_budget() {
        let path = unique_temp_path("mixed-budget");
        let mut store = ClipboardHistoryStore::load(&path, 10).unwrap();
        let png = encode_png_rgba(2, 2, &[255u8; 16]).unwrap();
        let img1 = store.record_image(&png, None, None, 1).unwrap();
        let img2 = store.record_image(&png, None, None, 2).unwrap();
        let oversized = vec![0u8; MAX_RICH_SELECTION_PNG_BYTES / 2 + 1];
        let err = mixed_formats(&[img1, img2], |_| Ok(oversized.clone())).unwrap_err();
        assert!(err.to_string().contains("budget"));
        store.clear_unpinned();
    }

    #[test]
    fn record_image_dedups_and_cleans_media_files_on_all_removal_paths() {
        let path = unique_temp_path("image-media-lifecycle");
        let parent = path.parent().unwrap().to_path_buf();
        let mut store = ClipboardHistoryStore::load(&path, 20).expect("load");
        let media_dir = parent.join("clipboard-media");

        let png_a = encode_png_rgba(2, 2, &[255u8; 16]).unwrap();
        let png_b = encode_png_rgba(2, 2, &[128u8; 16]).unwrap();
        let png_c = encode_png_rgba(2, 2, &[64u8; 16]).unwrap();
        let thumb_a = make_png_thumbnail_data_uri(2, 2, &[255u8; 16], THUMBNAIL_MAX_SIDE);

        // Reject invalid magic, empty, and > 8 MiB payloads.
        assert!(store.record_image(b"", None, None, 1).is_none());
        assert!(store.record_image(b"not-a-png", None, None, 1).is_none());
        let mut oversized = PNG_MAGIC.to_vec();
        oversized.resize(MAX_IMAGE_PNG_BYTES + 1, 0);
        assert!(store.record_image(&oversized, None, None, 1).is_none());

        let item_a = store
            .record_image(&png_a, thumb_a.clone(), Some("SnippingTool".into()), 100)
            .expect("record image a");
        let file_a = media_dir.join(format!("{}.png", item_a.id));
        assert!(file_a.is_file());
        assert_eq!(fs::read(&file_a).unwrap(), png_a);
        assert_eq!(store.get_item(&item_a.id).unwrap().id, item_a.id);

        for query in ["图片", "IMAGE"] {
            assert_eq!(store.search(query, 10)[0].id, item_a.id);
        }
        let view_a = item_a.to_view();
        assert_eq!(view_a.kind, "image");
        assert_eq!(view_a.image_data_uri, thumb_a);

        // Record B, then re-record identical A -> deduplicates by SHA-256 and moves A to front.
        let item_b = store.record_image(&png_b, None, None, 200).unwrap();
        let file_b = media_dir.join(format!("{}.png", item_b.id));
        assert!(file_b.is_file());

        let dedup_a = store.record_image(&png_a, None, None, 300).unwrap();
        assert_eq!(dedup_a.id, item_a.id);
        assert_eq!(store.items.len(), 2);
        assert_eq!(store.items[0].id, item_a.id);
        assert_eq!(dedup_a.captured_at_ms, 300);

        // delete() removes orphaned media file for item_b.
        assert!(store.delete(&item_b.id));
        assert!(!file_b.exists(), "delete() must remove clipboard-media png");
        assert!(file_a.is_file());

        // Pin item_a, record item_c, clear_unpinned() deletes item_c's png but keeps item_a's png.
        assert_eq!(store.toggle_pin(&item_a.id), Some(true));
        let item_c = store.record_image(&png_c, None, None, 400).unwrap();
        let file_c = media_dir.join(format!("{}.png", item_c.id));
        assert!(file_c.is_file());
        assert_eq!(store.clear_unpinned(), 1);
        assert!(
            !file_c.exists(),
            "clear_unpinned() must remove unpinned png"
        );
        assert!(file_a.is_file(), "pinned image png must remain");

        // Eviction via prune_unpinned_to_limit() removes oldest unpinned png.
        assert_eq!(store.toggle_pin(&item_a.id), Some(false));
        let mut evicted_media = Vec::new();
        for idx in 0..MIN_LIMIT {
            let mut px = vec![0u8; 16];
            px[0] = (idx as u8).saturating_add(1);
            px[3] = 255;
            let p = encode_png_rgba(2, 2, &px).unwrap();
            let it = store
                .record_image(&p, None, None, 500 + idx as u64)
                .unwrap();
            evicted_media.push(media_dir.join(format!("{}.png", it.id)));
        }
        assert_eq!(store.items.len(), MIN_LIMIT);
        assert!(
            !file_a.exists(),
            "prune_unpinned_to_limit() must delete evicted image png"
        );

        // clear_all() removes all remaining media files.
        assert_eq!(store.clear_all(), MIN_LIMIT);
        for f in evicted_media {
            assert!(!f.exists(), "clear_all() must delete {}", f.display());
        }

        let _ = fs::remove_dir_all(&parent);
    }

    #[test]
    fn cf_hdrop_utf16_parser_and_record_files_preview_and_search() {
        let paths = vec![
            r"C:\Users\alice\文档\foo.txt".to_string(),
            r"D:\Projects\lumen\bar.rs".to_string(),
            r"\\fileserver\share\baz.pdf".to_string(),
        ];
        let hdrop = build_cf_hdrop_bytes(&paths).expect("build CF_HDROP");
        let parsed = parse_cf_hdrop_bytes(&hdrop).expect("parse CF_HDROP");
        assert_eq!(parsed, paths);

        // Bounds checks reject truncated/malformed buffers.
        assert!(parse_cf_hdrop_bytes(&hdrop[..19]).is_none());
        let mut bad_offset = hdrop.clone();
        bad_offset[0..4].copy_from_slice(&9999u32.to_le_bytes());
        assert!(parse_cf_hdrop_bytes(&bad_offset).is_none());

        // ANSI CF_HDROP (fWide = 0) parses cleanly too.
        let mut ansi_hdrop = vec![0u8; 20];
        ansi_hdrop[0..4].copy_from_slice(&20u32.to_le_bytes());
        ansi_hdrop.extend_from_slice(b"C:\\temp\\one.txt\0C:\\temp\\two.txt\0\0");
        assert_eq!(
            parse_cf_hdrop_bytes(&ansi_hdrop),
            Some(vec![
                r"C:\temp\one.txt".to_string(),
                r"C:\temp\two.txt".to_string()
            ])
        );

        // record_files sanitizes, deduplicates, formats preview, and searches paths.
        let store_path = unique_temp_path("files-store");
        let mut store = ClipboardHistoryStore::load(&store_path, 50).unwrap();
        assert!(
            store
                .record_files(vec!["".into(), "   ".into(), "bad\0path".into()], None, 1)
                .is_none()
        );

        let single = store
            .record_files(
                vec![
                    r" C:\Users\alice\foo.txt ".into(),
                    r"C:\Users\alice\foo.txt".into(),
                ],
                Some("Explorer".into()),
                10,
            )
            .expect("single file");
        assert_eq!(single.kind, "files");
        assert_eq!(single.paths, vec![r"C:\Users\alice\foo.txt".to_string()]);
        assert_eq!(single.file_path.as_deref(), Some(r"C:\Users\alice\foo.txt"));
        assert_eq!(single.to_view().preview, "foo.txt");

        let multi = store
            .record_files(
                vec![
                    r"C:\docs\report.pdf".into(),
                    r"C:\docs\notes.md".into(),
                    r"C:\docs\budget.xlsx".into(),
                ],
                None,
                20,
            )
            .expect("multi files");
        let multi_view = multi.to_view();
        assert_eq!(multi_view.preview, "report.pdf (+2 files)");
        assert_eq!(multi_view.paths.len(), 3);

        // Search matches secondary path inside `paths` as well as first path.
        let hits = store.search("budget.xlsx", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, multi.id);

        // Legacy JSON without new fields deserializes cleanly.
        let legacy_json =
            r#"{"items":[{"id":"legacy-1","kind":"text","text":"hi","captured_at":42}]}"#;
        let legacy: ClipboardHistoryFile = serde_json::from_str(legacy_json).unwrap();
        let ClipboardHistoryFile::Envelope { items } = legacy else {
            panic!("expected envelope");
        };
        assert_eq!(items[0].id, "legacy-1");
        assert!(items[0].paths.is_empty());
        assert!(items[0].image_data_uri.is_none());
        assert!(items[0].sha256.is_none());

        let _ = fs::remove_dir_all(store_path.parent().unwrap());
    }

    #[test]
    fn bounded_non_empty_text_rejects_invisible_ax_placeholders() {
        assert_eq!(bounded_non_empty_text("\u{FFFC}", 64), None);
        assert_eq!(bounded_non_empty_text("\u{200B}", 64), None);
        assert_eq!(bounded_non_empty_text(" \u{FEFF}\n\u{0007}", 64), None);
        assert_eq!(bounded_non_empty_text("好", 64).as_deref(), Some("好"));
    }

    #[test]
    fn async_writer_is_lazy_coalesces_rapid_updates_flushes_and_drains_on_drop() {
        let store_path = unique_temp_path("async-writer");
        let mut store = ClipboardHistoryStore::load(&store_path, 50).unwrap();

        // Unused writer must NOT spawn a background thread, even after flush().
        let writer = ClipboardAsyncWriter::new();
        assert!(!writer.has_spawned_worker());
        writer.flush().expect("flush on unused writer");
        assert!(!writer.has_spawned_worker());
        assert!(!store_path.exists());

        // Rapid burst of 25 enqueued snapshots coalesces cleanly and flushes deterministically.
        for idx in 1..=25u64 {
            store.record_text(&format!("burst item {idx}"), idx);
            writer.enqueue(store_path.clone(), store.items.clone());
        }
        assert!(writer.has_spawned_worker());
        writer.flush().expect("flush burst");

        let reloaded = ClipboardHistoryStore::load(&store_path, 50).expect("reload after flush");
        assert_eq!(reloaded.items.len(), 25);
        assert_eq!(reloaded.items[0].text.as_deref(), Some("burst item 25"));

        // save_and_flush serializes clear_all after enqueued writes without stale overwrites.
        store.clear_all();
        writer
            .save_and_flush(store_path.clone(), store.items.clone())
            .expect("clear flush");
        let reloaded_empty =
            ClipboardHistoryStore::load(&store_path, 50).expect("reload after clear");
        assert!(reloaded_empty.items.is_empty());

        // Drop drains pending enqueue before returning.
        store.record_text("drained on drop", 99);
        writer.enqueue(store_path.clone(), store.items.clone());
        drop(writer);
        let reloaded_drop =
            ClipboardHistoryStore::load(&store_path, 50).expect("reload after drop");
        assert_eq!(reloaded_drop.items.len(), 1);
        assert_eq!(
            reloaded_drop.items[0].text.as_deref(),
            Some("drained on drop")
        );

        let _ = fs::remove_dir_all(store_path.parent().unwrap());
    }

    #[test]
    fn background_clipboard_policy_skips_open_when_disabled_or_sensitive_or_rdp_bridge() {
        let no_ignored: Vec<String> = Vec::new();
        // 1. Clipboard history disabled (even with selection_enabled=true) -> NEVER calls OpenClipboard!
        assert_eq!(
            decide_background_clipboard_action(
                false,
                true,
                false,
                Some(r"C:\Windows\System32\notepad.exe"),
                Some("Notepad"),
                false,
                &no_ignored,
            ),
            BackgroundClipboardAction::SkipOpenClipboard
        );

        // 2. Lock-free sensitive marker present -> NEVER calls OpenClipboard!
        assert_eq!(
            decide_background_clipboard_action(
                true,
                true,
                true,
                Some(r"C:\Program Files\1Password\1Password.exe"),
                None,
                false,
                &no_ignored,
            ),
            BackgroundClipboardAction::SkipOpenClipboard
        );

        // 3. RDP / VM clipboard bridges (by executable name OR CLIPBRDWNDCLASS across elevation) -> skip delayed rendering!
        for proc_name in [
            r"C:\Windows\System32\rdpclip.exe",
            "RDPCLIP.EXE",
            r"C:\Program Files\VMware\VMware Tools\vmtoolsd.exe",
            "spice-vdagent.exe",
            "VBoxTray.exe",
        ] {
            assert!(
                is_remote_clipboard_bridge(Some(proc_name), None),
                "expected remote bridge detection for {proc_name}"
            );
            assert_eq!(
                decide_background_clipboard_action(
                    true,
                    true,
                    false,
                    Some(proc_name),
                    None,
                    true,
                    &no_ignored,
                ),
                BackgroundClipboardAction::SkipRemoteDelayedRender
            );
        }
        assert_eq!(
            decide_background_clipboard_action(
                true,
                true,
                false,
                None,
                Some("CLIPBRDWNDCLASS"),
                true,
                &no_ignored,
            ),
            BackgroundClipboardAction::SkipRemoteDelayedRender
        );

        // 4. Local app copy with clipboard history enabled -> single OpenClipboard capture.
        assert_eq!(
            decide_background_clipboard_action(
                true,
                true,
                false,
                Some(r"C:\Windows\System32\notepad.exe"),
                Some("Notepad"),
                true,
                &no_ignored,
            ),
            BackgroundClipboardAction::CaptureSingleOpen
        );
    }

    #[test]
    fn ignored_clipboard_apps_normalize_exe_and_skip_before_open_clipboard() {
        let ignored = normalize_clipboard_ignored_apps([
            r"  C:\Program Files\KeePassXC\KeePassXC.EXE  ",
            "keepassxc",
            "1Password.exe",
            "   ",
            ".exe",
        ]);
        assert_eq!(ignored, vec!["keepassxc", "1password"]);

        // Matching owner with full path / mixed case / .exe suffix skips before OpenClipboard.
        assert!(is_ignored_clipboard_app(
            Some(r"C:\Program Files\KeePassXC\KeePassXC.exe"),
            &ignored
        ));
        assert!(is_ignored_clipboard_app(Some("  1PASSWORD.EXE "), &ignored));
        assert!(is_ignored_clipboard_app(
            Some("bitwarden.exe"),
            &[r"  Bitwarden.EXE ".to_string()]
        ));
        assert_eq!(
            decide_background_clipboard_action(
                true,
                true,
                false,
                Some(r"C:\Program Files\1Password\1Password.exe"),
                None,
                false,
                &ignored,
            ),
            BackgroundClipboardAction::SkipOpenClipboard
        );

        // Non-ignored app or missing owner preserves normal capture behavior.
        assert!(!is_ignored_clipboard_app(None, &ignored));
        assert!(!is_ignored_clipboard_app(
            Some(r"C:\Windows\System32\notepad.exe"),
            &ignored
        ));
        assert_eq!(
            decide_background_clipboard_action(true, true, false, None, None, false, &ignored),
            BackgroundClipboardAction::CaptureSingleOpen
        );
        assert_eq!(
            decide_background_clipboard_action(
                true,
                true,
                false,
                Some(r"C:\Windows\System32\notepad.exe"),
                Some("Notepad"),
                false,
                &ignored,
            ),
            BackgroundClipboardAction::CaptureSingleOpen
        );
    }

    #[test]
    fn clipboard_update_coalescer_collapses_bursts_and_ignores_self_writes() {
        let mut coalescer = ClipboardUpdateCoalescer::default();

        // Rapid burst (seq 10, 11, 12) arms timer and coalesces down to a single ready tick at seq 12.
        assert!(coalescer.on_update(10));
        assert!(coalescer.on_update(11));
        assert!(coalescer.on_update(12));
        assert_eq!(coalescer.take_ready(12), Some(12));

        // Duplicate notification or duplicate timer tick for seq 12 is ignored.
        assert!(!coalescer.on_update(12));
        assert_eq!(coalescer.take_ready(12), None);

        // Internal self-write (seq 13) clears pending work and suppresses subsequent timer ticks.
        coalescer.mark_ignored(13);
        assert!(!coalescer.on_update(13));
        assert_eq!(coalescer.take_ready(13), None);

        // Next external copy (seq 14) arms cleanly.
        assert!(coalescer.on_update(14));
        assert_eq!(coalescer.take_ready(14), Some(14));
    }

    #[test]
    fn update_text_edits_in_place_dedups_with_pinned_merge_and_refuses_non_text() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clip-edit-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clipboard-history.json");

        let mut store = ClipboardHistoryStore::load(&path, 50).unwrap();
        let first = store.record_text("alpha   text", 1_000).unwrap();
        let second = store.record_text("beta target", 2_000).unwrap();
        assert_eq!(store.toggle_pin(&first.id), Some(true));

        let files_item = store
            .record_files(vec![r"C:\docs\report.pdf".to_string()], None, 3_000)
            .unwrap();
        let png = encode_png_rgba(2, 2, &[255; 16]).unwrap();
        let img_item = store.record_image(&png, None, None, 4_000).unwrap();

        // Non-text items must be refused.
        assert!(store.update_text(&files_item.id, "nope").is_err());
        assert!(store.update_text(&img_item.id, "nope").is_err());

        // Empty / invisible text must be refused.
        assert!(store.update_text(&second.id, "   \n\t\u{200B} ").is_err());

        // Missing ID returns Ok(None).
        assert_eq!(store.update_text("missing-id", "hello"), Ok(None));

        // Valid text update modifies text & computed preview in place.
        let edited = store
            .update_text(&second.id, "updated   line1\nline2")
            .unwrap()
            .expect("edited item");
        assert_eq!(edited.id, second.id);
        assert_eq!(edited.text.as_deref(), Some("updated   line1\nline2"));
        assert_eq!(edited.to_view().preview, "updated line1 line2");
        assert!(!edited.pinned);

        // Editing to match another existing text item merges `pinned` and removes duplicate.
        let merged_dup = store
            .update_text(&second.id, "alpha   text")
            .unwrap()
            .expect("deduped edit");
        assert_eq!(merged_dup.id, second.id);
        assert!(merged_dup.pinned, "must inherit pinned=true from duplicate");
        assert!(
            store.get_item(&first.id).is_none(),
            "duplicate text item must be removed"
        );
        assert_eq!(
            store
                .items
                .iter()
                .filter(|i| i.kind == "text" && i.text.as_deref() == Some("alpha   text"))
                .count(),
            1
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_texts_preserves_order_skips_non_text_and_keeps_originals() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clip-merge-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clipboard-history.json");

        let mut store = ClipboardHistoryStore::load(&path, 50).unwrap();
        let a = store.record_text("first", 1_000).unwrap();
        let b = store.record_text("second", 2_000).unwrap();
        let c = store.record_text("third", 3_000).unwrap();
        let f = store
            .record_files(vec![r"C:\cloud\placeholder.docx".to_string()], None, 4_000)
            .unwrap();

        // Fewer than 2 valid text items (1 text + 1 files) returns None.
        assert!(
            store
                .merge_texts(&[a.id.clone(), f.id.clone()], "\n")
                .is_none()
        );
        // Duplicate of single ID returns None.
        assert!(
            store
                .merge_texts(&[a.id.clone(), a.id.clone()], "\n")
                .is_none()
        );

        // Caller order [c, f(skipped), a, b] with custom separator ", ".
        let merged = store
            .merge_texts(
                &[c.id.clone(), f.id.clone(), a.id.clone(), b.id.clone()],
                ", ",
            )
            .expect("merged item");
        assert_eq!(merged.kind, "text");
        assert_eq!(merged.text.as_deref(), Some("third, first, second"));
        assert_eq!(store.items[0].id, merged.id);
        // Non-destructive: all originals remain present.
        assert!(store.get_item(&a.id).is_some());
        assert!(store.get_item(&b.id).is_some());
        assert!(store.get_item(&c.id).is_some());
        assert!(store.get_item(&f.id).is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_many_removes_selected_items_and_cleans_up_image_media() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clip-delmany-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clipboard-history.json");

        let mut store = ClipboardHistoryStore::load(&path, 50).unwrap();
        let t1 = store.record_text("keep me", 1_000).unwrap();
        let t2 = store.record_text("delete me", 2_000).unwrap();
        let png1 = encode_png_rgba(2, 2, &[10; 16]).unwrap();
        let png2 = encode_png_rgba(2, 2, &[200; 16]).unwrap();
        let img_del = store.record_image(&png1, None, None, 3_000).unwrap();
        let img_keep = store.record_image(&png2, None, None, 4_000).unwrap();

        let del_media = PathBuf::from(img_del.file_path.as_deref().unwrap());
        let keep_media = PathBuf::from(img_keep.file_path.as_deref().unwrap());
        assert!(del_media.is_file());
        assert!(keep_media.is_file());

        let removed = store.delete_many(&[
            t2.id.clone(),
            img_del.id.clone(),
            "nonexistent-id".to_string(),
        ]);
        assert_eq!(removed, 2);
        assert!(store.get_item(&t1.id).is_some());
        assert!(store.get_item(&img_keep.id).is_some());
        assert!(store.get_item(&t2.id).is_none());
        assert!(store.get_item(&img_del.id).is_none());
        assert!(
            !del_media.exists(),
            "deleted image media must be cleaned up"
        );
        assert!(keep_media.is_file(), "kept image media must stay intact");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn consecutive_identical_copies_return_already_top_without_duplicates_for_text_image_and_files()
    {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clip-already-top-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. Consecutive identical text copies -> Recorded then AlreadyTop, items.len() == 1.
        let text_path = dir.join("text-history.json");
        let mut text_store = ClipboardHistoryStore::load(&text_path, 50).unwrap();
        let first_text = match text_store.record_text_with_outcome(
            "same text payload",
            1_000,
            Some("Code".into()),
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded on first text copy, got {other:?}"),
        };
        assert_eq!(text_store.items.len(), 1);

        let second_text =
            text_store.record_text_with_outcome("same text payload", 2_500, Some("Notepad".into()));
        assert_eq!(
            second_text,
            ClipboardRecordOutcome::AlreadyTop(first_text.clone())
        );
        assert_eq!(text_store.items.len(), 1);
        assert_eq!(
            text_store.items[0].captured_at_ms, 1_000,
            "AlreadyTop must not mutate top entry in place"
        );

        // 2. Consecutive identical image copies -> Recorded then AlreadyTop, items.len() == 1.
        let img_path = dir.join("image-history.json");
        let mut img_store = ClipboardHistoryStore::load(&img_path, 50).unwrap();
        let png = encode_png_rgba(2, 2, &[42; 16]).unwrap();
        let first_img = match img_store.record_image_with_outcome(
            &png,
            None,
            Some("SnippingTool".into()),
            3_000,
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded on first image copy, got {other:?}"),
        };
        assert_eq!(img_store.items.len(), 1);

        let second_img =
            img_store.record_image_with_outcome(&png, None, Some("SnippingTool".into()), 4_000);
        assert_eq!(
            second_img,
            ClipboardRecordOutcome::AlreadyTop(first_img.clone())
        );
        assert_eq!(img_store.items.len(), 1);
        assert_eq!(img_store.items[0].captured_at_ms, 3_000);

        // 3. Consecutive identical file copies -> Recorded then AlreadyTop, items.len() == 1.
        let files_path = dir.join("files-history.json");
        let mut files_store = ClipboardHistoryStore::load(&files_path, 50).unwrap();
        let paths = vec![
            r"C:\Users\alice\report.pdf".to_string(),
            r"C:\Users\alice\deck.pptx".to_string(),
        ];
        let first_files = match files_store.record_files_with_outcome(
            paths.clone(),
            Some("Explorer".into()),
            5_000,
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded on first files copy, got {other:?}"),
        };
        assert_eq!(files_store.items.len(), 1);

        let second_files =
            files_store.record_files_with_outcome(paths.clone(), Some("Explorer".into()), 6_000);
        assert_eq!(
            second_files,
            ClipboardRecordOutcome::AlreadyTop(first_files.clone())
        );
        assert_eq!(files_store.items.len(), 1);
        assert_eq!(files_store.items[0].captured_at_ms, 5_000);

        // Promoting a non-top (existing_idx > 0) duplicate still returns Recorded and moves to index 0.
        let _other = files_store
            .record_files(vec![r"C:\Users\alice\other.txt".to_string()], None, 7_000)
            .unwrap();
        assert_eq!(files_store.items.len(), 2);
        match files_store.record_files_with_outcome(paths, None, 8_000) {
            ClipboardRecordOutcome::Recorded(promoted) => {
                assert_eq!(promoted.id, first_files.id);
                assert_eq!(promoted.captured_at_ms, 8_000);
            }
            other => panic!("expected Recorded when promoting non-top item, got {other:?}"),
        }
        assert_eq!(files_store.items.len(), 2);
        assert_eq!(files_store.items[0].id, first_files.id);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sensitive_ttl_auto_expiry_pinned_immunity_and_ocr_image_path_resolution() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clip-ttl-ocr-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let store_path = dir.join("history.json");
        let mut store = ClipboardHistoryStore::load(&store_path, 50).unwrap();

        // 1. OTP & API keys get expires_at_ms = now + 90_000 when ttl_secs = 90; ordinary text stays None.
        let normal = match store.record_text_with_ttl(
            "Quarterly planning agenda for Friday",
            10_000,
            Some("Notepad".into()),
            90,
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded normal text, got {other:?}"),
        };
        assert_eq!(normal.expires_at_ms, None);

        let otp = match store.record_text_with_ttl(
            "Your verification code is 482910",
            10_000,
            Some("Chrome".into()),
            90,
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded OTP, got {other:?}"),
        };
        assert_eq!(otp.expires_at_ms, Some(100_000));

        let api_key = match store.record_text_with_ttl(
            "sk-proj-abcdefghijklmnopqrstuvwxyz123456",
            10_000,
            Some("Code".into()),
            90,
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded API key, got {other:?}"),
        };
        assert_eq!(api_key.expires_at_ms, Some(100_000));

        // ttl_secs = 0 disables auto-expiry even for sensitive text.
        let disabled_ttl = match store.record_text_with_ttl(
            "Your OTP is 918273",
            12_000,
            Some("Edge".into()),
            0,
        ) {
            ClipboardRecordOutcome::Recorded(it) => it,
            other => panic!("expected Recorded with ttl=0, got {other:?}"),
        };
        assert_eq!(disabled_ttl.expires_at_ms, None);

        // 2. Pinning an expiring item clears expires_at_ms so pinned items NEVER expire.
        assert_eq!(store.toggle_pin(&api_key.id), Some(true));
        let pinned_key = store.items.iter().find(|it| it.id == api_key.id).unwrap();
        assert!(pinned_key.pinned);
        assert_eq!(pinned_key.expires_at_ms, None);
        assert_eq!(store.next_expiry_ms(), Some(100_000));

        // 3. purge_expired before deadline evicts nothing; at/after deadline evicts ONLY unpinned expired items.
        assert_eq!(store.purge_expired(99_999), 0);
        assert_eq!(store.items.len(), 4);

        assert_eq!(store.purge_expired(100_000), 1);
        assert_eq!(store.items.len(), 3);
        assert!(!store.items.iter().any(|it| it.id == otp.id));
        assert!(store.items.iter().any(|it| it.id == api_key.id));
        assert!(store.items.iter().any(|it| it.id == normal.id));
        assert!(store.items.iter().any(|it| it.id == disabled_ttl.id));
        assert_eq!(store.next_expiry_ms(), None);

        // 4. resolve_ocr_image_path resolves captured images and single raster image file clips only.
        let png = encode_png_rgba(2, 2, &[99; 16]).unwrap();
        let captured_img = store.record_image(&png, None, None, 20_000).unwrap();
        assert!(
            captured_img
                .resolve_ocr_image_path()
                .is_some_and(|p| p.exists())
        );

        let local_shot = dir.join("screenshot.png");
        fs::write(&local_shot, &png).unwrap();
        let single_img_file = store
            .record_files(
                vec![local_shot.to_string_lossy().into_owned()],
                None,
                21_000,
            )
            .unwrap();
        assert_eq!(
            single_img_file.resolve_ocr_image_path().as_deref(),
            Some(local_shot.as_path())
        );

        let local_pdf = dir.join("spec.pdf");
        fs::write(&local_pdf, b"%PDF-1.7").unwrap();
        let pdf_file_clip = store
            .record_files(vec![local_pdf.to_string_lossy().into_owned()], None, 22_000)
            .unwrap();
        assert_eq!(pdf_file_clip.resolve_ocr_image_path(), None);
        assert_eq!(normal.resolve_ocr_image_path(), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v0170_clipboard_search_with_filter_ocr_text_and_full_body_excerpt() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-cb-search-filter-ocr-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clipboard-history.json");
        let mut store = ClipboardHistoryStore::load(&path, 50).unwrap();

        let long_body = format!(
            "{} quarterly revenue reconciliation invoice report {}",
            "Introductory boilerplate context words ".repeat(4),
            "trailing archive commentary notes ".repeat(4)
        );
        let text_clip = store
            .record_text_with_source(&long_body, 1_000, Some("Word".into()))
            .unwrap();
        store.toggle_pin(&text_clip.id);

        let png = encode_png_rgba(2, 2, &[42; 16]).unwrap();
        let img_clip = store
            .record_image(&png, None, Some("SnippingTool".into()), 2_000)
            .unwrap();
        // Persist OCR text via set_ocr_text and verify disk reload + UTF-8 safety.
        assert!(store.set_ocr_text(
            &img_clip.id,
            Some("发票抬头：深光科技 金额 2026 元".to_string())
        ));
        assert!(!store.set_ocr_text(
            &img_clip.id,
            Some("发票抬头：深光科技 金额 2026 元".to_string())
        ));
        let reloaded = ClipboardHistoryStore::load(&path, 50).unwrap();
        assert_eq!(
            reloaded
                .get_item(&img_clip.id)
                .and_then(|it| it.ocr_text.as_deref()),
            Some("发票抬头：深光科技 金额 2026 元")
        );

        let file_clip = store
            .record_files(
                vec![r"C:\Finance\q4-budget.xlsx".to_string()],
                Some("explorer".into()),
                3_000,
            )
            .unwrap();

        // 1. UI type filter chips filter cleanly across text / image / file / pinned.
        let (_, only_text) = store.search_with_filter("", ClipboardKindFilter::Text, 20);
        assert_eq!(only_text.len(), 1);
        assert_eq!(only_text[0].id, text_clip.id);
        assert_eq!(only_text[0].match_kind, None);

        let (_, only_img) = store.search_with_filter("", ClipboardKindFilter::Image, 20);
        assert_eq!(only_img.len(), 1);
        assert_eq!(only_img[0].id, img_clip.id);
        assert_eq!(
            only_img[0].ocr_text.as_deref(),
            Some("发票抬头：深光科技 金额 2026 元")
        );

        let (_, only_file) = store.search_with_filter("", ClipboardKindFilter::File, 20);
        assert_eq!(only_file.len(), 1);
        assert_eq!(only_file[0].id, file_clip.id);

        let (_, only_pinned) = store.search_with_filter("", ClipboardKindFilter::Pinned, 20);
        assert_eq!(only_pinned.len(), 1);
        assert_eq!(only_pinned[0].id, text_clip.id);

        // 2. Inline structured tokens override UI filter (`type:img`, `图片:发票`, bare `文件`).
        let (eff_img_prefix, ocr_hits) =
            store.search_with_filter("图片:发票 2026", ClipboardKindFilter::Text, 20);
        assert_eq!(eff_img_prefix.filter, ClipboardKindFilter::Image);
        assert_eq!(
            eff_img_prefix.explicit_filter,
            Some(ClipboardKindFilter::Image)
        );
        assert_eq!(ocr_hits.len(), 1);
        assert_eq!(ocr_hits[0].id, img_clip.id);
        assert_eq!(ocr_hits[0].match_kind.as_deref(), Some("ocr"));
        assert!(
            ocr_hits[0]
                .match_excerpt
                .as_deref()
                .is_some_and(|ex| ex.contains("发票"))
        );

        let (eff_type_img, type_img_hits) =
            store.search_with_filter("type:img 深光", ClipboardKindFilter::File, 20);
        assert_eq!(eff_type_img.filter, ClipboardKindFilter::Image);
        assert_eq!(type_img_hits.len(), 1);
        assert_eq!(type_img_hits[0].id, img_clip.id);

        let (eff_bare_file, bare_file_hits) =
            store.search_with_filter("文件", ClipboardKindFilter::All, 20);
        assert_eq!(eff_bare_file.filter, ClipboardKindFilter::File);
        assert_eq!(bare_file_hits.len(), 1);
        assert_eq!(bare_file_hits[0].id, file_clip.id);

        // 3. Multi-token full-body match on long text emits `body` + centered excerpt.
        let (_, body_hits) =
            store.search_with_filter("quarterly invoice", ClipboardKindFilter::All, 20);
        assert_eq!(body_hits.len(), 1);
        assert_eq!(body_hits[0].id, text_clip.id);
        assert_eq!(body_hits[0].match_kind.as_deref(), Some("body"));
        assert!(
            body_hits[0]
                .match_excerpt
                .as_deref()
                .is_some_and(|ex| ex.contains("quarterly") && ex.contains("invoice"))
        );

        // 4. Regression: legacy image items with sha256=None or Some("") keep a non-empty,
        //    OCR-invariant vector_digest so background OCR never invalidates cached image vectors.
        for legacy_sha in [None, Some(String::new())] {
            let mut legacy_img = ClipboardHistoryItem {
                id: "clip-legacy-img".to_string(),
                kind: "image".to_string(),
                text: None,
                file_path: Some(r"C:\Lumen\clipboard-media\clip-legacy-img.png".to_string()),
                image_data_uri: None,
                paths: Vec::new(),
                sha256: legacy_sha,
                source_app: Some("SnippingTool".to_string()),
                source_app_path: None,
                pinned: false,
                alias: None,
                captured_at_ms: 4_000,
                last_pasted_ms: None,
                expires_at_ms: None,
                ocr_text: None,
                byte_size: None,
            };
            let before_digest = legacy_img.vector_digest();
            assert!(!before_digest.is_empty());
            legacy_img.ocr_text = Some("Recognized diagram text".to_string());
            assert_eq!(
                legacy_img.vector_digest(),
                before_digest,
                "populating ocr_text on legacy image must not mutate vector_digest"
            );
            assert_eq!(legacy_img.to_live_clip_ref().digest, before_digest);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn v0170_rc2_clipboard_byte_size_structured_filters_and_recent_apps() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clip-rc2-filters-{}",
            ITEM_ID_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clipboard-history.json");
        let mut store = ClipboardHistoryStore::load(&path, 50).unwrap();

        // Reference clock: 2026-04-15 12:00:00 UTC (tz = +08:00 -> 20:00 local).
        let now_ms: u64 = 1_776_254_400_000;
        let tz_offset_secs: i32 = 8 * 3600;
        let yesterday_ms = now_ms - 86_400_000;

        // 1. Text clip records UTF-8 byte_size; file clip keeps byte_size = None (zero disk stat).
        let txt = store
            .record_text_with_source("hello world", now_ms - 1_000, Some("Code".into()))
            .unwrap();
        assert_eq!(txt.byte_size, Some(11));

        let cloud_file = store
            .record_files(
                vec![r"C:\OneDrive\CloudOnly\BigDeck.pptx".to_string()],
                Some("Explorer".into()),
                now_ms - 500,
            )
            .unwrap();
        assert_eq!(
            cloud_file.byte_size, None,
            "file clips must never stat disk for byte_size"
        );
        assert_eq!(cloud_file.effective_byte_size(), None);

        // 2. Large (>100 KiB) today WeChat image vs small (<100 KiB) WeChat image vs old large WeChat image.
        let small_png = encode_png_rgba(2, 2, &[12; 16]).unwrap();
        assert!(small_png.len() < 102_400);
        let small_img = store
            .record_image(&small_png, None, Some("WeChat".into()), now_ms - 2_000)
            .unwrap();
        assert_eq!(small_img.byte_size, Some(small_png.len() as u64));

        // Build a valid >100 KiB PNG (incompressible pseudo-random RGBA payload).
        let mut noisy = vec![0u8; 200 * 200 * 4];
        let mut seed: u32 = 0x1234_5678;
        for byte in &mut noisy {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *byte = (seed >> 24) as u8;
        }
        let big_png = encode_png_rgba(200, 200, &noisy).unwrap();
        assert!(
            big_png.len() > 102_400,
            "expected >100 KiB PNG, got {} bytes",
            big_png.len()
        );
        let big_today_img = store
            .record_image(&big_png, None, Some("WeChat".into()), now_ms - 3_000)
            .unwrap();
        assert_eq!(big_today_img.byte_size, Some(big_png.len() as u64));

        // Different >100 KiB image captured yesterday from WeChat.
        noisy[0] ^= 0xFF;
        let big_old_png = encode_png_rgba(200, 200, &noisy).unwrap();
        let big_old_img = store
            .record_image(&big_old_png, None, Some("WeChat".into()), yesterday_ms)
            .unwrap();
        assert_eq!(big_old_img.byte_size, Some(big_old_png.len() as u64));

        // Different >100 KiB image captured today from Chrome (wrong app).
        noisy[1] ^= 0xAA;
        let big_chrome_png = encode_png_rgba(200, 200, &noisy).unwrap();
        let _big_chrome_img = store
            .record_image(&big_chrome_png, None, Some("Chrome".into()), now_ms - 1_500)
            .unwrap();

        // 3. Combined `kind:image size:>100kb time:today app:WeChat` matches ONLY `big_today_img`.
        let (eff, hits) = store.search_lexical_hits_at(
            "kind:image size:>100kb time:today app:WeChat",
            ClipboardKindFilter::All,
            20,
            Some(now_ms),
            tz_offset_secs,
        );
        assert_eq!(eff.filter, ClipboardKindFilter::Image);
        assert_eq!(eff.explicit_filter, Some(ClipboardKindFilter::Image));
        assert!(eff.size_filter.is_some());
        assert!(eff.time_filter.is_some());
        assert_eq!(eff.app_filter.as_deref(), Some("wechat"));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, big_today_img.id);

        // 4. Legacy JSON text item missing `byte_size` computes text.len() in memory.
        let legacy_json = r#"{"items":[{"id":"clip-legacy-txt","kind":"text","text":"0123456789abcdef","source_app":"Notepad","captured_at_ms":1776254399000}]}"#;
        let legacy_path = dir.join("legacy-history.json");
        fs::write(&legacy_path, legacy_json).unwrap();
        let legacy_store = ClipboardHistoryStore::load(&legacy_path, 50).unwrap();
        assert_eq!(legacy_store.items[0].byte_size, None);
        assert_eq!(legacy_store.items[0].effective_byte_size(), Some(16));
        assert_eq!(
            legacy_store.items[0].to_lexical_candidate().byte_size,
            Some(16)
        );
        let (_, legacy_hits) = legacy_store.search_lexical_hits_at(
            "size:>=16b",
            ClipboardKindFilter::All,
            10,
            Some(now_ms),
            tz_offset_secs,
        );
        assert_eq!(legacy_hits.len(), 1);
        assert_eq!(legacy_hits[0].id, "clip-legacy-txt");

        // 5. Recent source apps are deduplicated case-insensitively in recency order.
        let apps = store.recent_source_apps(8);
        assert_eq!(apps, vec!["Chrome", "WeChat", "Explorer", "Code"]);

        let _ = fs::remove_dir_all(&dir);
    }
}
