//! Independent local index. The CLI and native launcher share this implementation.
pub mod agent;
pub mod clipboard_index;
mod content;
mod diagnose;
mod docx;
mod external;
mod ffi;
mod filter_policy;
#[cfg(test)]
mod formal_proofs;
mod gemma;
mod image_decode;
mod image_search;
mod index;
mod legacy_office;
pub mod local_openai;
pub mod migrate;
mod model;
mod name_fast;
#[cfg(windows)]
mod ocr_windows;
mod pdf_text;
mod pinyin;
mod platform;
mod progress;
mod query;
pub mod rag;
mod scope_paths;
mod semantic;
mod vector;
mod watch;

pub use lumen_domain as domain;
pub use lumen_net as net;
pub use lumen_preview as preview;

pub use content::{
    ContentBatch, apply_content_scope, apply_content_scope_with_filter,
    apply_content_scope_with_image_ocr, index_content, preview_content_scope,
};
pub use diagnose::verify_cached_access;
pub use diagnose::{
    Diagnosis, Reason as DiagnoseReason, diagnose, diagnose_local_openai, diagnose_with_model,
    validate_hit,
};
pub use external::{VolumeStatus, forget_volume, index_volume, volumes};
#[allow(unused_imports)]
pub(crate) use filter_policy::is_venv_dir_name;
pub(crate) use filter_policy::{
    CODE_EXTENSIONS, ContentCategory, PROSE_EXTENSIONS, backup_or_archive_segment,
    content_noise_dir, development_noise, development_noise_name, is_python_venv_dir,
    transient_noise_file,
};
pub use filter_policy::{ContentFilter, FilenameFilter, MAX_CODE_DOCUMENT};
pub use gemma::{
    GemmaBackend, GemmaInstallStatus, GemmaModel, ID as GEMMA_MODEL_ID,
    last_runtime_stderr_excerpt as gemma_last_runtime_stderr_excerpt,
};
pub use image_search::{
    ImageCoverage, ImageSearchSession, MAX_IMAGE_RESULTS, MODEL_ID as IMAGE_MODEL_ID,
    coverage as image_coverage, has_image_vectors, image_batch, image_scope, image_status,
};
pub use index::{
    MftCandidateEntry, MftEnumOutcome, MftEnumSummary, MftVolumeProvider, MftVolumeRequest,
    VolumeInitialScanTelemetry, WindowsInitialIndexPolicy, backfill_cjk_bigrams_batch,
    index_is_complete, scan, scan_with_control, scan_with_policy, scan_with_progress,
};
pub use local_openai::{
    LocalOpenAiConfig, LocalOpenAiWorker, ValidatedEndpoint, validate_local_http_url,
    validate_local_http_url_syntax, validate_loopback_url,
};
pub use lumen_net::{
    LocalHttpPolicy, is_allowed_http_base_url, is_allowed_local_http_host,
    is_local_or_private_lan_ip, is_private_lan_ip,
};
pub use model::{Model, ModelBackend};
pub use name_fast::NameIndexStats;
pub(crate) use name_fast::bucket_generation;
pub use platform::{
    MemoryTier, effective_memory_gib, idle_matrix_ttl, low_power_mode, memory_tier,
    on_battery_power, set_background_process_priority, set_background_thread_priority,
};
pub use progress::{ScanPhase, ScanProgress, ScanProgressReporter};
pub use query::allows_semantic as query_allows_semantic;
pub(crate) use scope_paths::{
    has_dot_component, is_sensitive_credential_file, scope_ancestor, sensitive_path, system_path,
};
pub use semantic::{
    EmbedBatch, GemmaCoverage, GemmaSearchSession, SemanticSearchSession, embed, embed_batch,
    embed_local_openai, embed_local_openai_batch, embed_with_backend, gemma_coverage,
    local_openai_coverage, local_openai_stored_coverage, stream_local_openai,
};
pub use watch::{
    WatchEvent, WatchStop, watch, watch_with_control, watch_with_launch_progress,
    watch_with_policy, watch_with_progress, watch_with_stop,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use unicode_normalization::UnicodeNormalization;

pub const MAX_DOCUMENT: u64 = 2 * 1024 * 1024;
const SCHEMA_VERSION: i64 = 6;
const LEGACY_SCHEMA_VERSIONS: std::ops::RangeInclusive<i64> = 1..=5;
const DATABASE_APPLICATION_ID: i64 = 0x4c554d4e; // LUMN

pub use pinyin::{PinyinKeyMap, offline_pinyin_with_spans as pinyin_key_map};

/// Convert `text` into `(full, initials)` lowercase ASCII pinyin search keys.
///
/// On macOS this delegates to `platform::pinyin` (`CoreFoundation`); on other
/// platforms it uses the offline pure-Rust Hanzi-to-Pinyin table.
pub fn pinyin_keys(text: &str) -> (String, String) {
    #[cfg(target_os = "macos")]
    {
        platform::pinyin(text)
    }
    #[cfg(not(target_os = "macos"))]
    {
        pinyin::offline_pinyin(text)
    }
}

pub fn available_ocr_languages() -> Vec<String> {
    #[cfg(windows)]
    {
        ocr_windows::available_languages()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn ocr_image_bytes(bytes: &[u8]) -> Result<String> {
    #[cfg(windows)]
    {
        ocr_windows::extract_text_from_bytes(bytes)
    }
    #[cfg(not(windows))]
    {
        let _ = bytes;
        bail!("Windows OCR requires Windows")
    }
}

/// Safely decode an `.xlsx` workbook byte slice into its preview JSON payload
/// (`{"sheets":[{"name":...,"rows":...,"truncated":...}]}`) using `lumen-preview`,
/// without requiring an `unsafe` C FFI round-trip.
pub fn preview_xlsx_json(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || (bytes.len() as u64) > crate::docx::MAX_ARCHIVE {
        return None;
    }
    lumen_preview::extract_xlsx_preview_json(bytes).ok()
}

pub fn standard_database() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
        {
            return local_app_data.join("Lumen").join("index.sqlite");
        }
        let home = std::env::var_os("USERPROFILE")
            .filter(|value| !value.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|value| !value.is_empty()))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join("AppData")
            .join("Local")
            .join("Lumen")
            .join("index.sqlite")
    }
    #[cfg(not(windows))]
    {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        home.join("Library")
            .join("Application Support")
            .join("Lumen")
            .join("index.sqlite")
    }
}

pub(crate) fn default_volume_root() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(drive) = std::env::var_os("SystemDrive")
            .or_else(|| std::env::var_os("SYSTEMDRIVE"))
            .and_then(|value| value.into_string().ok())
            .filter(|value| !value.is_empty())
        {
            let trimmed = drive.trim_end_matches(['\\', '/']);
            return PathBuf::from(format!("{trimmed}\\"));
        }
        PathBuf::from(r"C:\")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/")
    }
}

pub(crate) fn is_volume_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path == Path::new("/") || (path.is_absolute() && path.parent().is_none())
    }
    #[cfg(not(windows))]
    {
        path == Path::new("/")
    }
}

/// Returns `true` when `path` resides on a removable, optical, remote/SMB, or USB external drive
/// that must be indexed via `index_volume` rather than the primary catalog.
pub fn is_external_path(path: &Path) -> bool {
    absolute(path).is_ok_and(|abs| external::is_external(&abs))
}

pub(crate) fn child_prefix_bounds(root: &str) -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        let base = root.trim_end_matches(['/', '\\']);
        vec![
            (format!("{base}\\"), format!("{base}]")),
            (format!("{base}/"), format!("{base}0")),
        ]
    }
    #[cfg(not(windows))]
    {
        let base = root.strip_suffix('/').unwrap_or(root);
        vec![(format!("{base}/"), format!("{base}0"))]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    pub roots: Vec<PathBuf>,
    pub allow: Vec<PathBuf>,
    pub deny: Vec<PathBuf>,
    pub documents: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_roots: Option<Vec<PathBuf>>,
    pub pdf_helper: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_helper_policy: Option<PdfHelperPolicy>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image_ocr: bool,
    // Keep existing Scope literals source-compatible without accepting a helper path.
    #[doc(hidden)]
    #[serde(skip)]
    pub image_ocr_helper: Option<std::convert::Infallible>,
    /// Which files below `content_roots` have their content (text, images)
    /// indexed. Filename search is never affected.
    #[serde(default, skip_serializing_if = "ContentFilter::is_default")]
    pub content_filter: ContentFilter,
    /// Opt-in exclusions from the index itself, independent of content selection.
    #[serde(default, skip_serializing_if = "FilenameFilter::is_empty")]
    pub filename_filter: FilenameFilter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfHelperPolicy {
    Manual,
    Bundled,
}

impl Scope {
    #[cfg(any(target_os = "macos", windows))]
    #[cfg_attr(windows, allow(dead_code))]
    fn unspecified(&self) -> bool {
        self.roots.is_empty()
            && self.allow.is_empty()
            && self.deny.is_empty()
            && self.content_roots.is_none()
            && !self.documents
            && self.pdf_helper.is_none()
            && !self.image_ocr
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        if !self.roots.is_empty() {
            self.roots.clone()
        } else if !self.allow.is_empty() {
            self.allow.clone()
        } else {
            vec![default_volume_root()]
        }
    }

    pub fn allows(&self, path: &Path) -> bool {
        !self.excludes(path)
            && (self.allow.is_empty()
                || self
                    .allow
                    .iter()
                    .any(|p| path.starts_with(p) || p.starts_with(path)))
    }

    fn is_external_excluded(&self, path: &Path) -> bool {
        #[cfg(windows)]
        {
            external::is_external(path)
                && !self
                    .roots
                    .iter()
                    .any(|root| external::is_external(root) && path.starts_with(root))
        }
        #[cfg(not(windows))]
        {
            path.starts_with("/Volumes")
                && !self
                    .roots
                    .iter()
                    .any(|root| root.starts_with("/Volumes") && path.starts_with(root))
        }
    }

    fn excludes(&self, path: &Path) -> bool {
        self.deny.iter().any(|p| platform::denied_by(path, p))
            || self.is_sensitive_excluded(path)
            || transient_noise_file(path)
            || development_noise(path, &self.roots)
            || self.is_system_excluded(path)
            || is_sensitive_credential_file(path)
            || self.is_external_excluded(path)
    }

    fn explicit_anchors(&self) -> impl Iterator<Item = &PathBuf> {
        self.roots
            .iter()
            .chain(&self.allow)
            .chain(self.content_roots.iter().flatten())
    }

    fn explicit_hidden_anchors(&self) -> impl Iterator<Item = &PathBuf> {
        self.explicit_anchors().filter(|path| {
            has_dot_component(path)
                && !scope_paths::has_hard_sensitive_dot_segment(path)
                && !scope_paths::has_library_sensitive_tail(path)
                && !scope_paths::has_im_internal_segment(path)
        })
    }

    fn explicit_system_anchors(&self) -> impl Iterator<Item = &PathBuf> {
        self.explicit_anchors().filter(|path| {
            (system_path(path) || scope_ancestor(path))
                && !scope_paths::has_library_sensitive_tail(path)
                && !scope_paths::has_hard_sensitive_dot_segment(path)
                && !scope_paths::has_im_internal_segment(path)
        })
    }

    fn within_explicit_hidden_anchor(&self, path: &Path) -> bool {
        self.explicit_hidden_anchors().any(|anchor| {
            path.strip_prefix(anchor)
                .is_ok_and(|tail| !has_dot_component(tail))
        })
    }

    fn within_explicit_system_anchor(&self, path: &Path) -> bool {
        let in_home_library = scope_paths::is_scoped_system_container(path);
        let in_system = path == Path::new("/System") || path.starts_with("/System/");
        self.explicit_system_anchors().any(|anchor| {
            path.starts_with(anchor)
                && (!in_system || anchor.starts_with("/System"))
                && (in_system
                    || !in_home_library
                    || scope_paths::is_scoped_system_container(anchor))
        })
    }

    pub(crate) fn is_hidden_traversal_ancestor(&self, path: &Path) -> bool {
        if !has_dot_component(path)
            || scope_paths::has_hard_sensitive_dot_segment(path)
            || scope_paths::has_im_internal_segment(path)
            || (scope_paths::has_library_sensitive_tail(path)
                && !scope_paths::is_wework_caches_traversal_ancestor(path))
            || self.within_explicit_hidden_anchor(path)
        {
            return false;
        }
        self.explicit_hidden_anchors()
            .any(|anchor| anchor != path && anchor.starts_with(path))
            || scope_paths::curated_harness_match(path)
                == Some(scope_paths::CuratedMatch::TraversalAncestor)
    }

    fn is_system_traversal_ancestor(&self, path: &Path) -> bool {
        if scope_paths::has_hard_sensitive_dot_segment(path)
            || scope_paths::has_im_internal_segment(path)
        {
            return false;
        }
        if scope_ancestor(path) {
            return true;
        }
        if self.within_explicit_system_anchor(path) {
            return false;
        }
        if scope_paths::has_library_sensitive_tail(path)
            && !scope_paths::is_wework_caches_traversal_ancestor(path)
        {
            return false;
        }
        if system_path(path)
            && self
                .explicit_system_anchors()
                .any(|anchor| anchor != path && anchor.starts_with(path))
        {
            return true;
        }
        scope_paths::curated_app_match(path) == Some(scope_paths::CuratedMatch::TraversalAncestor)
    }

    pub(crate) fn is_traversal_ancestor(&self, path: &Path) -> bool {
        self.is_hidden_traversal_ancestor(path) || self.is_system_traversal_ancestor(path)
    }

    pub(crate) fn is_sensitive_excluded(&self, path: &Path) -> bool {
        if scope_paths::has_hard_sensitive_dot_segment(path)
            || scope_paths::has_im_internal_segment(path)
            || is_sensitive_credential_file(path)
            || (scope_paths::has_library_sensitive_tail(path)
                && !scope_paths::is_wework_caches_traversal_ancestor(path))
        {
            return true;
        }
        if !has_dot_component(path) {
            return false;
        }
        if self.within_explicit_hidden_anchor(path)
            || self.is_hidden_traversal_ancestor(path)
            || scope_paths::curated_harness_match(path).is_some()
        {
            return false;
        }
        true
    }

    pub(crate) fn is_system_excluded(&self, path: &Path) -> bool {
        if !system_path(path) {
            return false;
        }
        if scope_paths::has_im_internal_segment(path)
            || (scope_paths::has_library_sensitive_tail(path)
                && !scope_paths::is_wework_caches_traversal_ancestor(path))
        {
            return true;
        }
        if self.within_explicit_system_anchor(path) || self.is_system_traversal_ancestor(path) {
            return false;
        }
        scope_paths::curated_app_match(path).is_none()
    }

    pub(crate) fn default_seed_paths(&self) -> Vec<PathBuf> {
        if !self.roots.iter().any(|root| is_volume_root(root)) || !self.allow.is_empty() {
            return Vec::new();
        }
        scope_paths::collect_default_seed_paths(
            |path| self.allows(path) && self.roots.iter().any(|root| path.starts_with(root)),
            |path| self.is_traversal_ancestor(path),
        )
    }
}

fn norm(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.nfkc().flat_map(char::to_lowercase).collect()
    }
}

pub(crate) fn fts_phrase(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

pub(crate) fn secure_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    if !path.exists() {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(path)?;
    }
    if !fs::symlink_metadata(path)?.is_dir() {
        bail!("index directory is not a regular directory");
    }
    Ok(())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

#[cfg(unix)]
pub(crate) fn open_private_file(path: &Path) -> Result<fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    // Create with restrictive permissions before SQLite creates WAL side files.
    #[cfg(target_os = "macos")]
    let flags = libc::O_NOFOLLOW_ANY;
    #[cfg(not(target_os = "macos"))]
    let flags = libc::O_NOFOLLOW;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(flags)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.permissions().mode() & 0o077 != 0
    {
        bail!("index must be a user-only regular file (0600)");
    }
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn open_private_file(path: &Path) -> Result<fs::File> {
    use std::os::windows::fs::MetadataExt;
    if let Ok(existing) = fs::symlink_metadata(path)
        && (!existing.is_file() || platform::is_windows_reparse_point(existing.file_attributes()))
    {
        bail!("index must be a regular file");
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || platform::is_windows_reparse_point(metadata.file_attributes()) {
        bail!("index must be a regular file");
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn open_private_file(path: &Path) -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    if !file.metadata()?.is_file() {
        bail!("index must be a regular file");
    }
    Ok(file)
}

const CREATE_ITEM_UNVERIFIED: &str =
    "CREATE INDEX IF NOT EXISTS item_unverified ON item(id) WHERE availability='unverified';";

const CREATE_CJK_BIGRAM_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS content_cjk_bigram(
        gram TEXT NOT NULL,
        doc_id INTEGER NOT NULL,
        PRIMARY KEY(gram, doc_id)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS idx_content_cjk_bigram_doc ON content_cjk_bigram(doc_id);
";

fn has_item_unverified_index(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='item_unverified')",
        [],
        |r| r.get(0),
    )
}

pub(crate) fn ensure_cjk_bigram_schema(conn: &Connection) -> Result<()> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='content_cjk_bigram')",
        [],
        |r| r.get(0),
    )?;
    if !has_table {
        conn.execute_batch(CREATE_CJK_BIGRAM_SCHEMA)?;
    }
    let has_ready_key: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM info WHERE key='cjk_bigram_ready')",
        [],
        |r| r.get(0),
    )?;
    if !has_ready_key {
        let has_docs: bool =
            conn.query_row("SELECT EXISTS(SELECT 1 FROM document)", [], |r| r.get(0))?;
        if !has_docs {
            conn.execute(
                "INSERT OR IGNORE INTO info(key,value) VALUES('cjk_bigram_ready','1')",
                [],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn cjk_bigram_ready(conn: &Connection) -> rusqlite::Result<bool> {
    let ready: Option<String> = conn
        .prepare_cached("SELECT value FROM info WHERE key='cjk_bigram_ready'")?
        .query_row([], |r| r.get(0))
        .optional()?;
    Ok(ready.as_deref() == Some("1"))
}

/// Returns `true` when `err` (or any cause in its chain) is SQLite's
/// `SQLITE_INTERRUPT` (`OperationInterrupted`) error.
pub fn is_sqlite_interrupted(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<rusqlite::Error>(),
            Some(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::OperationInterrupted
        )
    })
}

fn open_write(path: &Path, exclusive_indexer: bool) -> Result<(Connection, Option<fs::File>)> {
    #[cfg(unix)]
    use std::os::fd::AsRawFd;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        secure_dir(parent)?;
    }
    // Darwin flock on the database itself conflicts with SQLite's locks.
    let lease = if exclusive_indexer {
        let lock = open_private_file(&with_suffix(path, "-watch-lock"))
            .context("open index writer lease")?;
        #[cfg(unix)]
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error()).context(
                "cannot acquire index writer lease; another index or watch may be running",
            );
        }
        #[cfg(windows)]
        if let Err(err) = lock.try_lock() {
            let io_err = match err {
                fs::TryLockError::WouldBlock => {
                    std::io::Error::from(std::io::ErrorKind::WouldBlock)
                }
                fs::TryLockError::Error(inner) => inner,
            };
            return Err(io_err).context(
                "cannot acquire index writer lease; another index or watch may be running",
            );
        }
        Some(lock)
    } else {
        None
    };
    let metadata = open_private_file(path)?.metadata()?;
    let mut conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    // Unlike journal_mode, synchronous is a per-connection setting.
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "wal_autocheckpoint", 1000)?;
    conn.pragma_update(None, "journal_size_limit", 67_108_864)?;
    conn.pragma_update(None, "cache_size", -16_000)?;
    let _ = conn.pragma_update(None, "mmap_size", 67_108_864_i64);
    match catalog_schema(&conn)? {
        (DATABASE_APPLICATION_ID, SCHEMA_VERSION) => {
            if !name_fast::has_mtime(&conn)?
                || !name_fast::has_generation_buckets(&conn)?
                || !name_fast::has_item_size(&conn)?
                || !name_fast::has_item_delta(&conn)?
            {
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let added_mtime = if !name_fast::has_mtime(&tx)? {
                    tx.execute_batch(
                        "ALTER TABLE item ADD COLUMN mtime INTEGER NOT NULL DEFAULT 0;",
                    )?;
                    true
                } else {
                    false
                };
                let added_size = if !name_fast::has_item_size(&tx)? {
                    name_fast::ensure_item_size_schema(&tx)?;
                    true
                } else {
                    false
                };
                if added_mtime
                    || added_size
                    || !name_fast::has_generation_buckets(&tx)?
                    || !name_fast::has_item_delta(&tx)?
                {
                    name_fast::install_generation(&tx)?;
                    tx.commit()?;
                }
            }
        }
        (DATABASE_APPLICATION_ID, version) if LEGACY_SCHEMA_VERSIONS.contains(&version) => {
            migrate_catalog(&mut conn)?;
        }
        (0, 0) if metadata.len() == 0 => {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            migrate_catalog(&mut conn)?;
        }
        _ => bail!("not a supported Lumen index; no changes made"),
    }
    image_search::migrate_legacy_scope(&mut conn)?;
    image_search::ensure_schema(&conn)?;
    semantic::ensure_active_pending_queue(&conn)?;
    if !has_item_unverified_index(&conn)? {
        let _ = conn.execute_batch(CREATE_ITEM_UNVERIFIED);
    }
    ensure_cjk_bigram_schema(&conn)?;
    Ok((conn, lease))
}

fn catalog_schema(conn: &Connection) -> rusqlite::Result<(i64, i64)> {
    conn.query_row(
        "SELECT application_id,user_version FROM pragma_application_id,pragma_user_version",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
}

fn migrate_catalog(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Another writer may have migrated while we were acquiring the lock.
    let (uninitialized, prior_version) = match catalog_schema(&tx)? {
        (DATABASE_APPLICATION_ID, SCHEMA_VERSION) => return Ok(()),
        (DATABASE_APPLICATION_ID, version) if LEGACY_SCHEMA_VERSIONS.contains(&version) => {
            (false, version)
        }
        (0, 0) => (true, 0),
        _ => bail!("not a supported Lumen index; no changes made"),
    };
    if uninitialized {
        tx.pragma_update(None, "application_id", DATABASE_APPLICATION_ID)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS item(
          id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, display TEXT NOT NULL,
          kind TEXT NOT NULL, availability TEXT NOT NULL, name TEXT NOT NULL,
          full TEXT NOT NULL, initials TEXT NOT NULL, searchable_path TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE IF NOT EXISTS name_fts USING fts5(name,full,initials,searchable_path,
          content='item', content_rowid='id', tokenize='trigram');
        CREATE TABLE IF NOT EXISTS document(id INTEGER PRIMARY KEY, body TEXT NOT NULL,
          normalized TEXT NOT NULL);
        CREATE VIRTUAL TABLE IF NOT EXISTS content_fts USING fts5(normalized,
          content='document', content_rowid='id', tokenize='trigram');
        CREATE TABLE IF NOT EXISTS embedding(id INTEGER PRIMARY KEY, vector BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS info(key TEXT PRIMARY KEY, value TEXT NOT NULL);
    ",
        )?;
    } else {
        if prior_version < 5 {
            // Convert legacy standalone name_fts into an external-content FTS5 table
            // backed by `item`, eliminating the duplicate `name_fts_content` copy.
            tx.execute_batch(
                "DROP TABLE IF EXISTS name_fts;
                 CREATE VIRTUAL TABLE name_fts USING fts5(name,full,initials,searchable_path,
                   content='item', content_rowid='id', tokenize='trigram');
                 INSERT INTO name_fts(name_fts) VALUES('rebuild');",
            )?;
        }
        if prior_version < 6 {
            // Convert legacy standalone content_fts into an external-content FTS5 table
            // backed by `document(normalized)`, eliminating the duplicate `content_fts_content` copy.
            tx.execute_batch(
                "DROP TABLE IF EXISTS content_fts;
                 CREATE VIRTUAL TABLE content_fts USING fts5(normalized,
                   content='document', content_rowid='id', tokenize='trigram');
                 INSERT INTO content_fts(content_fts) VALUES('rebuild');",
            )?;
        }
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS document_state(id INTEGER PRIMARY KEY, stamp TEXT NOT NULL);",
    )?;
    if !semantic::installed(&tx)? {
        tx.execute_batch(semantic::SCHEMA)?;
    }
    tx.execute_batch("DROP INDEX IF EXISTS semantic_pending;")?;
    tx.execute_batch(semantic::SKIP_SCHEMA)?;
    tx.execute_batch(semantic::VERSIONED_SCHEMA)?;
    tx.execute_batch(content::SCHEMA)?;
    if !name_fast::has_mtime(&tx)? {
        tx.execute_batch("ALTER TABLE item ADD COLUMN mtime INTEGER NOT NULL DEFAULT 0;")?;
    }
    name_fast::ensure_item_size_schema(&tx)?;
    name_fast::install_generation(&tx)?;
    tx.execute_batch(CREATE_ITEM_UNVERIFIED)?;
    ensure_cjk_bigram_schema(&tx)?;
    if !uninitialized {
        // Retain the user's scope settings, but require a policy pass and a
        // fresh journal seed even if the serialized scope is unchanged.
        tx.execute(
            "DELETE FROM info WHERE key IN ('scope_policy_v3','scope_policy_v4',
             'watch_checkpoint_v1','watch_replay_overlap_v1','watch_reconciled_at','walk_sample')",
            [],
        )?;
    }
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn read_sqlite_pragmas_for(tier: MemoryTier) -> (i64, i64) {
    match tier {
        MemoryTier::Low => (-8_000, 67_108_864),
        MemoryTier::Balanced => (-32_000, 268_435_456),
        MemoryTier::High => (-64_000, 536_870_912),
    }
}

pub fn open_read(path: &Path) -> Result<Connection> {
    let path = absolute(path)?;
    if !fs::symlink_metadata(&path)?.is_file() {
        bail!("index is not a regular file");
    }
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(3))?;
    let (cache_size, mmap_size) = read_sqlite_pragmas_for(memory_tier());
    connection.pragma_update(None, "cache_size", cache_size)?;
    let _ = connection.pragma_update(None, "mmap_size", mmap_size);
    let (application, version) = catalog_schema(&connection)?;
    if application != DATABASE_APPLICATION_ID
        || (version != SCHEMA_VERSION && !LEGACY_SCHEMA_VERSIONS.contains(&version))
    {
        bail!("no supported index was found");
    }
    Ok(connection)
}

#[derive(Debug, Default, Serialize)]
pub struct ScanStats {
    pub roots: Vec<String>,
    pub items: u64,
    pub skipped: u64,
    pub entries_unreadable: u64,
    #[serde(default)]
    pub entries_visited: u64,
    pub bulk_directories: u64,
    pub fallback_directories: u64,
    pub provider_metadata_only: u64,
    pub placeholders: u64,
    pub documents: u64,
    pub documents_not_read: u64,
    pub elapsed_ms: u128,
}

fn absolute(p: &Path) -> Result<PathBuf> {
    use std::path::Component::*;
    #[cfg(windows)]
    let p = if p.as_os_str().is_empty() {
        std::env::current_dir()?
    } else {
        std::path::absolute(p)?
    };
    #[cfg(not(windows))]
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    let mut normalized = PathBuf::new();
    for c in p.components() {
        match c {
            ParentDir => {
                normalized.pop();
            }
            CurDir => {}
            value => normalized.push(value.as_os_str()),
        }
    }
    // Canonicalize /tmp on macOS for developer fixture paths without following arbitrary links.
    #[cfg(target_os = "macos")]
    for prefix in ["/tmp", "/var"] {
        if let Ok(rest) = normalized.strip_prefix(prefix) {
            return Ok(PathBuf::from(format!("/private{prefix}")).join(rest));
        }
    }
    Ok(normalized)
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Name,
    Text,
    Semantic,
    All,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hit {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub availability: String,
    pub matched_by: String,
    pub snippet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_stamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_page: Option<u32>,
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

fn row_hit(row: &rusqlite::Row<'_>, reason: &str) -> rusqlite::Result<Hit> {
    Ok(Hit {
        path: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        availability: row.get(3)?,
        matched_by: reason.to_string(),
        snippet: None,
        document_stamp: None,
        pdf_page: None,
        score: None,
        mtime: None,
        size_bytes: None,
    })
}

pub(crate) fn apply_hit_meta(hit: &mut Hit, mtime: i64, size_bytes: Option<i64>) {
    hit.mtime = (mtime > 0).then_some(mtime);
    hit.size_bytes = if hit.kind == "file" {
        size_bytes.and_then(|b| u64::try_from(b).ok())
    } else {
        None
    };
}

fn document_stamp_sql(conn: &Connection) -> rusqlite::Result<(&'static str, &'static str)> {
    let has_state: bool = conn
        .prepare_cached("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='document_state')")?
        .query_row([], |r| r.get(0))?;
    if has_state {
        Ok(("ds.stamp", "LEFT JOIN document_state ds ON ds.id=d.id"))
    } else {
        Ok(("NULL", ""))
    }
}

fn read_document_stamp(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<String>> {
    let stamp: Option<String> = row.get("document_stamp")?;
    Ok(stamp.and_then(|stamp| {
        // The index may append an extractor version or a helper signature.
        // Normalize both legacy 7-field and current 5-field rows to the
        // five filesystem metadata fields (dev:ino:size:mtime:mtime_nsec).
        index::stamp_prefix(&stamp).map(str::to_owned)
    }))
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn is_norm_starter(ch: char) -> bool {
    ch.is_ascii()
        || (!unicode_normalization::char::is_combining_mark(ch)
            && !matches!(ch, '\u{1100}'..='\u{11FF}' | '\u{D7B0}'..='\u{D7FF}' | '\u{FF9E}' | '\u{FF9F}'))
}

fn next_safe_boundary(s: &str, pos: usize, max: usize) -> usize {
    if pos >= max {
        return max;
    }
    let mut idx = ceil_char_boundary(s, pos);
    while idx < max {
        if let Some(ch) = s[idx..].chars().next() {
            if is_norm_starter(ch) {
                return idx;
            }
            idx += ch.len_utf8();
        } else {
            return max;
        }
    }
    max
}

fn prev_safe_boundary(s: &str, pos: usize, min: usize) -> usize {
    let mut idx = floor_char_boundary(s, pos);
    while idx > min {
        if s[idx..].chars().next().is_some_and(is_norm_starter) {
            return idx;
        }
        idx = floor_char_boundary(s, idx - 1);
    }
    min
}

fn find_ascii_case_insensitive(hay: &[u8], lower_needle: &[u8]) -> Option<usize> {
    let nlen = lower_needle.len();
    if nlen == 0 || nlen > hay.len() {
        return None;
    }
    let first_lo = lower_needle[0].to_ascii_lowercase();
    let first_mask = if first_lo.is_ascii_lowercase() {
        0x20
    } else {
        0
    };
    let last_idx = nlen - 1;
    let last_lo = lower_needle[last_idx].to_ascii_lowercase();
    let last_mask = if last_lo.is_ascii_lowercase() {
        0x20
    } else {
        0
    };
    let limit = hay.len() - nlen + 1;

    const BLOCK: usize = 32;
    let mut i = 0usize;
    while i + BLOCK <= limit {
        let c1 = &hay[i..i + BLOCK];
        let c2 = &hay[i + last_idx..i + last_idx + BLOCK];
        let mut any = 0u8;
        for j in 0..BLOCK {
            let m1 = (c1[j] | first_mask) == first_lo;
            let m2 = (c2[j] | last_mask) == last_lo;
            any |= u8::from(m1 & m2);
        }
        if any != 0 {
            for j in 0..BLOCK {
                let pos = i + j;
                if ((c1[j] | first_mask) == first_lo)
                    && ((c2[j] | last_mask) == last_lo)
                    && hay[pos..pos + nlen].eq_ignore_ascii_case(lower_needle)
                {
                    return Some(pos);
                }
            }
        }
        i += BLOCK;
    }

    while i < limit {
        if ((hay[i] | first_mask) == first_lo)
            && ((hay[i + last_idx] | last_mask) == last_lo)
            && hay[i..i + nlen].eq_ignore_ascii_case(lower_needle)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn map_norm_offset_to_source(slice: &str, match_byte: usize) -> usize {
    if match_byte == 0 {
        return 0;
    }
    let mut boundaries = vec![0usize];
    for (idx, ch) in slice.char_indices() {
        if idx > 0 && is_norm_starter(ch) {
            boundaries.push(idx);
        }
    }
    let mut lo = 0usize;
    let mut hi = boundaries.len();
    let mut scratch = String::new();
    while lo + 1 < hi {
        let mid = lo + (hi - lo) / 2;
        let b = boundaries[mid];
        scratch.clear();
        scratch.extend(slice[..b].nfkc().flat_map(char::to_lowercase));
        if scratch.len() <= match_byte {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    boundaries[lo]
}

pub(crate) fn find_normalized_match_from(
    text: &str,
    normalized_needle: &str,
    start: usize,
    norm_buf: &mut String,
) -> Option<usize> {
    if start > text.len() {
        return None;
    }
    let start = ceil_char_boundary(text, start);
    if normalized_needle.is_empty() {
        return Some(start);
    }
    if start >= text.len() {
        return None;
    }
    let tail = &text[start..];
    if tail.is_ascii() && normalized_needle.is_ascii() {
        return find_ascii_case_insensitive(tail.as_bytes(), normalized_needle.as_bytes())
            .map(|rel| start + rel);
    }
    let min_overlap = normalized_needle.len().saturating_mul(4).max(512);
    let chunk_bytes = min_overlap.saturating_mul(2).clamp(16 * 1024, 256 * 1024);
    let scan_end = text.len();
    let mut chunk_start = start;
    while chunk_start < scan_end {
        let target_end = (chunk_start + chunk_bytes).min(scan_end);
        let chunk_end = next_safe_boundary(text, target_end, scan_end);
        let slice = &text[chunk_start..chunk_end];
        if slice.is_ascii() {
            if normalized_needle.is_ascii()
                && let Some(rel) =
                    find_ascii_case_insensitive(slice.as_bytes(), normalized_needle.as_bytes())
            {
                return Some(chunk_start + rel);
            }
        } else {
            norm_buf.clear();
            norm_buf.extend(slice.nfkc().flat_map(char::to_lowercase));
            if let Some(match_byte) = norm_buf.find(normalized_needle) {
                let rel = map_norm_offset_to_source(slice, match_byte);
                let abs = chunk_start + rel;
                debug_assert!(text.is_char_boundary(abs));
                return Some(abs);
            }
        }
        if chunk_end == scan_end {
            break;
        }
        let next_raw = chunk_end.saturating_sub(min_overlap);
        let mut next_start = prev_safe_boundary(text, next_raw, chunk_start);
        if next_start <= chunk_start {
            next_start = next_safe_boundary(text, chunk_start + 1, chunk_end);
        }
        chunk_start = next_start;
    }
    None
}

fn find_normalized_match(text: &str, needle: &str) -> Option<usize> {
    if let Some(pos) = text.find(needle).filter(|pos| text.is_char_boundary(*pos)) {
        return Some(pos);
    }
    let trimmed = needle.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed != needle
        && let Some(pos) = text.find(trimmed).filter(|pos| text.is_char_boundary(*pos))
    {
        return Some(pos);
    }
    let query_norm = norm(trimmed);
    if query_norm.is_empty() {
        return None;
    }
    let scan_end = floor_char_boundary(text, text.len().min(MAX_DOCUMENT as usize));
    let mut norm_buf = String::new();
    find_normalized_match_from(&text[..scan_end], &query_norm, 0, &mut norm_buf)
}

pub(crate) fn short_snippet_at(text: &str, match_pos: Option<usize>) -> String {
    let start_byte = match_pos
        .filter(|&pos| pos <= text.len() && text.is_char_boundary(pos))
        .map(|pos| {
            text[..pos]
                .char_indices()
                .rev()
                .nth(27)
                .map_or(0, |(idx, _)| idx)
        })
        .unwrap_or(0);
    text[start_byte..].chars().take(110).collect()
}

fn short_snippet(text: &str, query: &str) -> String {
    short_snippet_at(text, find_normalized_match(text, query))
}

pub fn search(
    conn: &Connection,
    query: &str,
    mode: Mode,
    limit: usize,
    model: Option<&Model>,
) -> Result<Vec<Hit>> {
    search_with_backend(conn, query, mode, limit, model.map(ModelBackend::Helper))
}

pub fn search_with_backend(
    conn: &Connection,
    query: &str,
    mode: Mode,
    limit: usize,
    model: Option<ModelBackend<'_>>,
) -> Result<Vec<Hit>> {
    let mut hits = search_with_names(conn, query, mode, limit, model, None)?;
    if let Some(database) = conn.path().filter(|path| !path.is_empty()) {
        external::append_hits(
            Path::new(database),
            query,
            mode,
            limit.clamp(1, 100),
            &mut hits,
        );
    }
    Ok(hits)
}

#[derive(Clone, PartialEq, Eq)]
struct CatalogStatusKey {
    name_gen: String,
    scan: String,
}

#[derive(Clone, PartialEq, Eq)]
struct ContentStatusKey {
    doc_gen: String,
    name_gen: String,
    scope: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct ImagesStatusKey {
    img_gen: String,
    image_skip_count: i64,
    name_gen: String,
    scope: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct SemanticStatusKey {
    vec_gen: String,
    scope: Option<String>,
    gemma_pending_model: Option<String>,
    has_unprepared_doc: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct StatusStamp {
    catalog: CatalogStatusKey,
    content: ContentStatusKey,
    images: ImagesStatusKey,
    semantic: SemanticStatusKey,
}

#[derive(Clone)]
struct CachedCatalogShard {
    key: CatalogStatusKey,
    scan_report: serde_json::Value,
    items: i64,
    unverified: i64,
}

#[derive(Clone)]
struct CachedContentShard {
    key: ContentStatusKey,
    documents: i64,
    content: serde_json::Value,
}

#[derive(Clone)]
struct CachedImagesShard {
    key: ImagesStatusKey,
    images: serde_json::Value,
}

#[derive(Clone)]
struct CachedSemanticShard {
    key: SemanticStatusKey,
    embeddings: serde_json::Value,
    embedded_chunks: serde_json::Value,
    embedding_chunk_limit: serde_json::Value,
    memory_tier: serde_json::Value,
    gemma: serde_json::Value,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct StatusShardRecomputeCounts {
    catalog: usize,
    content: usize,
    images: usize,
    semantic: usize,
}

#[derive(Clone, Default)]
struct CachedStatus {
    catalog: Option<CachedCatalogShard>,
    content: Option<CachedContentShard>,
    images: Option<CachedImagesShard>,
    semantic: Option<CachedSemanticShard>,
    base_report: Option<serde_json::Value>,
    #[cfg(test)]
    recompute_counts: StatusShardRecomputeCounts,
}

fn read_status_stamp(conn: &Connection) -> Result<Option<StatusStamp>> {
    let mut name_gen = None;
    let mut doc_gen = None;
    let mut vec_gen = None;
    let mut img_gen = None;
    let mut scan = None;
    let mut scope = None;
    let mut gemma_pending_model = None;
    let mut stmt = conn.prepare_cached(
        "SELECT key, value FROM info WHERE key IN (
            'name_generation','doc_generation','vec_generation','img_generation',
            'scan','scope','gemma_pending_model'
        )",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let value: String = row.get(1)?;
        match key.as_str() {
            "name_generation" => name_gen = Some(value),
            "doc_generation" => doc_gen = Some(value),
            "vec_generation" => vec_gen = Some(value),
            "img_generation" => img_gen = Some(value),
            "scan" => scan = Some(value),
            "scope" => scope = Some(value),
            "gemma_pending_model" => gemma_pending_model = Some(value),
            _ => {}
        }
    }
    let (Some(name_gen), Some(doc_gen), Some(vec_gen), Some(img_gen), Some(scan)) =
        (name_gen, doc_gen, vec_gen, img_gen, scan)
    else {
        return Ok(None);
    };
    let has_unprepared_doc = conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='semantic_document')",
        )?
        .query_row([], |r| r.get::<_, bool>(0))?
        && conn
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM semantic_document WHERE prepared=0)")?
            .query_row([], |r| r.get::<_, bool>(0))?;
    let image_skip_count = if conn
        .prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='image_skip')",
        )?
        .query_row([], |r| r.get::<_, bool>(0))?
    {
        conn.prepare_cached("SELECT count(*) FROM image_skip")?
            .query_row([], |r| r.get::<_, i64>(0))?
    } else {
        0
    };
    Ok(Some(StatusStamp {
        catalog: CatalogStatusKey {
            name_gen: name_gen.clone(),
            scan,
        },
        content: ContentStatusKey {
            doc_gen,
            name_gen: name_gen.clone(),
            scope: scope.clone(),
        },
        images: ImagesStatusKey {
            img_gen,
            image_skip_count,
            name_gen,
            scope: scope.clone(),
        },
        semantic: SemanticStatusKey {
            vec_gen,
            scope,
            gemma_pending_model,
            has_unprepared_doc,
        },
    }))
}

/// Add the public scope fields to an index status report when requested.
pub fn attach_scope(
    conn: &Connection,
    mut report: serde_json::Value,
    include_scope: bool,
) -> Result<serde_json::Value> {
    if include_scope && let Some(scope) = saved_index_scope(conn)? {
        report["scope"] = serde_json::json!({
            "roots": scope.roots,
            "allow": scope.allow,
            "deny": scope.deny,
            "documents": scope.documents,
            "content_roots": scope.content_roots,
            "content_filter": scope.content_filter,
        });
        if !scope.filename_filter.is_empty() {
            report["scope"]["filename_filter"] = serde_json::to_value(scope.filename_filter)?;
        }
    }
    Ok(report)
}

struct ProgressCancelState {
    generation: u64,
    latest_gen: Arc<AtomicU64>,
}

unsafe extern "C" fn progress_cancel_callback(ctx: *mut std::ffi::c_void) -> std::ffi::c_int {
    // SAFETY: `ctx` is owned by `ProgressHandlerGuard`, which unregisters the SQLite
    // progress handler in `Drop` before deallocating `ctx`.
    let state = unsafe { &*(ctx as *const ProgressCancelState) };
    std::ffi::c_int::from(state.latest_gen.load(Ordering::Relaxed) != state.generation)
}

struct ProgressHandlerGuard {
    db: *mut rusqlite::ffi::sqlite3,
    ctx: *mut ProgressCancelState,
}

impl ProgressHandlerGuard {
    fn install(conn: &Connection, generation: u64, latest_gen: &Arc<AtomicU64>) -> Self {
        let ctx = Box::into_raw(Box::new(ProgressCancelState {
            generation,
            latest_gen: Arc::clone(latest_gen),
        }));
        // SAFETY: `conn` remains exclusively borrowed for the guard's entire lifetime,
        // and `Drop` clears the SQLite progress handler before freeing `ctx`.
        let db = unsafe { conn.handle() };
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(
                db,
                2000,
                Some(progress_cancel_callback),
                ctx.cast(),
            );
        }
        Self { db, ctx }
    }
}

impl Drop for ProgressHandlerGuard {
    fn drop(&mut self) {
        // SAFETY: Clear SQLite's callback pointer before freeing `self.ctx`.
        unsafe {
            rusqlite::ffi::sqlite3_progress_handler(self.db, 0, None, std::ptr::null_mut());
            drop(Box::from_raw(self.ctx));
        }
    }
}

/// A persistent reader for the native launcher's request stream.
pub struct SearchSession {
    conn: Connection,
    interrupt: Arc<rusqlite::InterruptHandle>,
    names: Option<name_fast::NameFast>,
    status_cache: std::sync::Mutex<Option<CachedStatus>>,
}

impl SearchSession {
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_names(path, true)
    }

    pub fn open_with_names(path: &Path, enable_name_index: bool) -> Result<Self> {
        let path = absolute(path)?;
        let conn = open_read(&path)?;
        let interrupt = Arc::new(conn.get_interrupt_handle());
        let names = enable_name_index.then(|| name_fast::NameFast::new(&path, &conn));
        Ok(Self {
            conn,
            interrupt,
            names,
            status_cache: std::sync::Mutex::new(None),
        })
    }

    /// Return a lock-free SQLite interrupt handle for cancelling in-flight queries
    /// on this session from another thread.
    pub fn interrupt_handle(&self) -> Arc<rusqlite::InterruptHandle> {
        Arc::clone(&self.interrupt)
    }

    /// Check previously presented hits in order without reopening the main catalog.
    pub fn validate(&self, hits: &[diagnose::HitInput<'_>]) -> Vec<bool> {
        let Some(database) = self.conn.path().filter(|path| !path.is_empty()) else {
            return vec![false; hits.len()];
        };
        diagnose::validate_session_hits(&self.conn, Path::new(database), hits)
    }

    /// Report scan coverage and embedding counts from one consistent catalog snapshot.
    pub fn status(&self, include_scope: bool) -> Result<serde_json::Value> {
        diagnose::read_snapshot(&self.conn, |snapshot| {
            let Some(stamp) = read_status_stamp(snapshot)? else {
                return status_with_scope(snapshot, include_scope);
            };
            let prev = self
                .status_cache
                .lock()
                .ok()
                .and_then(|guard| guard.clone())
                .unwrap_or_default();
            let catalog_hit = prev
                .catalog
                .as_ref()
                .is_some_and(|shard| shard.key == stamp.catalog);
            let content_hit = prev
                .content
                .as_ref()
                .is_some_and(|shard| shard.key == stamp.content);
            let images_hit = prev
                .images
                .as_ref()
                .is_some_and(|shard| shard.key == stamp.images);
            let semantic_hit = prev
                .semantic
                .as_ref()
                .is_some_and(|shard| shard.key == stamp.semantic);
            if catalog_hit
                && content_hit
                && images_hit
                && semantic_hit
                && let Some(base_report) = prev.base_report
            {
                return attach_scope(snapshot, base_report, include_scope);
            }
            #[cfg(test)]
            let mut recompute_counts = prev.recompute_counts;
            let catalog = if catalog_hit {
                prev.catalog.expect("catalog shard checked")
            } else {
                #[cfg(test)]
                {
                    recompute_counts.catalog += 1;
                }
                compute_catalog_shard(snapshot, stamp.catalog)?
            };
            let content = if content_hit {
                prev.content.expect("content shard checked")
            } else {
                #[cfg(test)]
                {
                    recompute_counts.content += 1;
                }
                compute_content_shard(snapshot, stamp.content)?
            };
            let images = if images_hit {
                prev.images.expect("images shard checked")
            } else {
                #[cfg(test)]
                {
                    recompute_counts.images += 1;
                }
                compute_images_shard(snapshot, stamp.images)?
            };
            let semantic = if semantic_hit {
                prev.semantic.expect("semantic shard checked")
            } else {
                #[cfg(test)]
                {
                    recompute_counts.semantic += 1;
                }
                compute_semantic_shard(snapshot, stamp.semantic)?
            };
            let base_report = assemble_status_report(&catalog, &content, &images, &semantic);
            if let Ok(mut guard) = self.status_cache.lock() {
                *guard = Some(CachedStatus {
                    catalog: Some(catalog),
                    content: Some(content),
                    images: Some(images),
                    semantic: Some(semantic),
                    base_report: Some(base_report.clone()),
                    #[cfg(test)]
                    recompute_counts,
                });
            }
            attach_scope(snapshot, base_report, include_scope)
        })
    }

    #[cfg(test)]
    fn status_shard_recompute_counts(&self) -> StatusShardRecomputeCounts {
        self.status_cache
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(|cache| cache.recompute_counts))
            .unwrap_or_default()
    }

    /// Return a paragraph-aligned window around a matched snippet or query in a scoped document.
    pub fn excerpt(
        &self,
        path: &str,
        query: Option<&str>,
        snippet: Option<&str>,
        max_chars: usize,
    ) -> Result<Option<String>> {
        let path = path.trim();
        if path.is_empty() {
            return Ok(None);
        }
        diagnose::read_snapshot(&self.conn, |snapshot| {
            let candidate = Path::new(path);
            if external::is_external(candidate) {
                return Ok(None);
            }
            let Some(scope) = saved_index_scope(snapshot)? else {
                return Ok(None);
            };
            if !scope.documents
                || !scope.roots.iter().any(|root| candidate.starts_with(root))
                || !scope.allows(candidate)
                || (scope.content_roots.is_some()
                    && !index::in_explicit_content_root(&scope, candidate))
            {
                return Ok(None);
            }
            let body: Option<String> = snapshot
                .prepare_cached(
                    "SELECT d.body FROM item i JOIN document d ON d.id=i.id
                     WHERE i.path=?1 AND i.availability IN ('local','provider_metadata_only')",
                )?
                .query_row([path], |row| row.get(0))
                .optional()?;
            Ok(body
                .as_deref()
                .and_then(|text| excerpt_window(text, query, snippet, max_chars)))
        })
    }

    pub fn recent_files(&mut self, limit: usize) -> Result<Vec<Hit>> {
        if let Some(names) = self.names.as_mut() {
            names.recent_files(&self.conn, limit)
        } else {
            name_fast::recent_files_sql(&self.conn, limit)
        }
    }

    pub fn recent_files_if_ready(&mut self, limit: usize) -> Result<Option<Vec<Hit>>> {
        if let Some(names) = self.names.as_mut() {
            names.recent_files_if_ready(&self.conn, limit)
        } else {
            Ok(None)
        }
    }

    pub fn name_index_stats(&self) -> Option<NameIndexStats> {
        self.names.as_ref().map(name_fast::NameFast::stats)
    }

    pub fn search(&mut self, query: &str, mode: Mode, limit: usize) -> Result<Vec<Hit>> {
        let mut hits =
            match search_with_names(&self.conn, query, mode, limit, None, self.names.as_mut()) {
                Ok(hits) => hits,
                Err(err) if is_sqlite_interrupted(&err) => {
                    if !self.conn.is_autocommit() {
                        let _ = self.conn.execute_batch("ROLLBACK");
                    }
                    return Ok(Vec::new());
                }
                Err(err) => return Err(err),
            };
        if let Some(database) = self.conn.path().filter(|path| !path.is_empty()) {
            external::append_hits(
                Path::new(database),
                query,
                mode,
                limit.clamp(1, 100),
                &mut hits,
            );
        }
        Ok(hits)
    }

    /// Execute a search with a SQLite progress-handler cancellation check tied to
    /// `(generation, latest_gen)`. If `latest_gen` advances past `generation` mid-scan,
    /// SQLite aborts within ~0.5 ms and this method returns `Ok(Vec::new())` cleanly.
    pub fn search_cancellable(
        &mut self,
        query: &str,
        mode: Mode,
        limit: usize,
        generation: u64,
        latest_gen: &Arc<AtomicU64>,
    ) -> Result<Vec<Hit>> {
        if latest_gen.load(Ordering::Relaxed) != generation {
            return Ok(Vec::new());
        }
        let result = {
            let _guard = ProgressHandlerGuard::install(&self.conn, generation, latest_gen);
            search_with_names(&self.conn, query, mode, limit, None, self.names.as_mut())
        };
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
        let mut hits = match result {
            Ok(hits) => hits,
            Err(err) if is_sqlite_interrupted(&err) => return Ok(Vec::new()),
            Err(err) => return Err(err),
        };
        if latest_gen.load(Ordering::Relaxed) != generation {
            return Ok(Vec::new());
        }
        if let Some(database) = self.conn.path().filter(|path| !path.is_empty()) {
            external::append_hits(
                Path::new(database),
                query,
                mode,
                limit.clamp(1, 100),
                &mut hits,
            );
        }
        Ok(hits)
    }
}

pub(crate) fn fuse_lexical_hits(
    name_hits: Vec<Hit>,
    text_hits: Vec<Hit>,
    sort: lumen_domain::SearchSort,
    limit: usize,
) -> Vec<Hit> {
    use lumen_domain::search_fusion::{
        LexicalFusionOptions, LexicalItem, LexicalSortMeta, fuse_lexical_lanes_sorted,
        is_weak_path_match,
    };
    let name_items = name_hits
        .into_iter()
        .map(|hit| LexicalItem {
            key: hit.path.clone(),
            is_weak_path: is_weak_path_match(&hit.matched_by),
            value: hit,
        })
        .collect();
    let text_items = text_hits
        .into_iter()
        .map(|hit| LexicalItem {
            key: hit.path.clone(),
            is_weak_path: false,
            value: hit,
        })
        .collect();
    fuse_lexical_lanes_sorted(
        name_items,
        text_items,
        LexicalFusionOptions::new(true, limit).with_sort(sort),
        |existing, text_hit| {
            if is_weak_path_match(&existing.matched_by) {
                existing.matched_by = text_hit.matched_by;
            }
            if existing.snippet.is_none() {
                existing.snippet = text_hit.snippet;
            }
            if existing.pdf_page.is_none() {
                existing.pdf_page = text_hit.pdf_page;
            }
            if existing.document_stamp.is_none() {
                existing.document_stamp = text_hit.document_stamp;
            }
            if existing.mtime.is_none() {
                existing.mtime = text_hit.mtime;
            }
            if existing.size_bytes.is_none() {
                existing.size_bytes = text_hit.size_bytes;
            }
        },
        |hit| LexicalSortMeta {
            mtime: hit.mtime,
            size_bytes: hit.size_bytes,
            is_dir: hit.kind == "directory",
        },
    )
}

fn search_with_names(
    conn: &Connection,
    query: &str,
    mode: Mode,
    limit: usize,
    model: Option<ModelBackend<'_>>,
    names: Option<&mut name_fast::NameFast>,
) -> Result<Vec<Hit>> {
    let q = norm(query.trim());
    if q.is_empty() || q.len() > 512 {
        return Ok(vec![]);
    }
    let limit = limit.clamp(1, 100);
    let hybrid_overfetch = mode == Mode::All && model.is_some();
    let lex_limit = if hybrid_overfetch {
        limit.saturating_mul(2).clamp(limit, 100)
    } else {
        limit
    };
    let terms = query::Terms::parse(&q);
    let run = |snapshot: &Connection| -> Result<(Option<i64>, Vec<Hit>)> {
        let cached = if matches!(mode, Mode::Name | Mode::All) {
            match names {
                Some(names) => names.search(snapshot, &q, terms.as_ref(), lex_limit)?,
                None => None,
            }
        } else {
            None
        };
        if let Some(terms) = terms.as_ref() {
            let (generation, cached_names) =
                cached.map_or((None, None), |(v, hits)| (Some(v), Some(hits)));
            let mut hits = if mode == Mode::Name && cached_names.is_some() {
                cached_names.unwrap_or_default()
            } else if mode != Mode::Semantic {
                query::search(snapshot, terms, mode, lex_limit, cached_names)?
            } else {
                Vec::new()
            };
            if terms.permits_semantic() {
                append_semantic_hits(snapshot, query, mode, limit, model, &mut hits)?;
            } else {
                hits.truncate(limit);
            }
            return Ok((generation, hits));
        }
        let (version, mut name_hits) =
            cached.map_or((None, Vec::new()), |(v, hits)| (Some(v), hits));
        if version.is_none() && matches!(mode, Mode::Name | Mode::All) {
            name_hits = name_fast::search_disk(snapshot, &q, lex_limit)?;
        }
        let mut text_hits = Vec::new();
        if matches!(mode, Mode::Text | Mode::All) {
            let char_count = q.chars().count();
            let use_cjk_bigram =
                char_count == 2 && index::is_cjk_bigram(&q) && cjk_bigram_ready(snapshot)?;
            // The short-text query can drive the join in item path order. An
            // empty document table should not lead to a catalog-wide pass.
            let should_query = char_count >= 3
                || use_cjk_bigram
                || snapshot
                    .prepare_cached("SELECT EXISTS(SELECT 1 FROM document)")?
                    .query_row([], |row| row.get::<_, bool>(0))?;
            if should_query {
                let (stamp, state_join) = document_stamp_sql(snapshot)?;
                let has_mtime = name_fast::has_mtime(snapshot)?;
                let has_item_size = name_fast::has_item_size(snapshot)?;
                let mtime_select = if has_mtime { "i.mtime" } else { "0" };
                let (size_select, size_join) = if has_item_size {
                    ("s.bytes", "LEFT JOIN item_size s ON s.id=i.id")
                } else {
                    ("NULL", "")
                };
                let sql = if char_count >= 3 {
                    format!("SELECT i.path,i.display,i.kind,i.availability,d.body,{stamp} AS document_stamp,d.id,{mtime_select},{size_select}
                             FROM content_fts JOIN item i ON i.id=content_fts.rowid JOIN document d ON d.id=i.id
                             {state_join} {size_join} WHERE content_fts MATCH ?1 AND ?2 IS NOT NULL
                             AND i.availability<>'unverified' ORDER BY rank,i.path LIMIT ?3")
                } else if use_cjk_bigram {
                    format!(
                        // Drive from content_cjk_bigram PK(gram, doc_id) so 2-char CJK
                        // lookups never scan document or item tables.
                        "SELECT i.path,i.display,i.kind,i.availability,d.body,{stamp} AS document_stamp,d.id,{mtime_select},{size_select}
                             FROM content_cjk_bigram cb
                             CROSS JOIN document d ON d.id=cb.doc_id
                             CROSS JOIN item i ON i.id=d.id
                             {state_join} {size_join} WHERE ?1 IS NOT NULL AND cb.gram=?2 AND instr(d.normalized,?2)>0
                             AND i.availability<>'unverified' ORDER BY i.path LIMIT ?3"
                    )
                } else {
                    format!(
                        // Start at documents instead of scanning all items for ORDER BY i.path.
                        "SELECT i.path,i.display,i.kind,i.availability,d.body,{stamp} AS document_stamp,d.id,{mtime_select},{size_select}
                             FROM document d CROSS JOIN item i ON i.id=d.id
                             {state_join} {size_join} WHERE ?1 IS NOT NULL AND instr(d.normalized,?2)>0
                             AND i.availability<>'unverified' ORDER BY i.path LIMIT ?3"
                    )
                };
                let mut stmt = snapshot.prepare_cached(&sql)?;
                let mut pending_pdfs: Vec<(usize, i64, String)> = Vec::new();
                let rows = stmt.query_map(params![fts_phrase(&q), q, lex_limit as i64], |r| {
                    let mut h = row_hit(r, "text")?;
                    let text: String = r.get(4)?;
                    h.document_stamp = read_document_stamp(r)?;
                    let mtime: i64 = r.get(7)?;
                    let size_bytes: Option<i64> = r.get(8)?;
                    apply_hit_meta(&mut h, mtime, size_bytes);
                    let is_stamped_pdf = h.document_stamp.is_some()
                        && index::DocumentKind::for_path(Path::new(&h.path))
                            == Some(index::DocumentKind::Pdf);
                    if is_stamped_pdf {
                        Ok((h, Some((r.get::<_, i64>(6)?, text))))
                    } else {
                        h.snippet = Some(short_snippet(&text, &q));
                        Ok((h, None))
                    }
                })?;
                for row in rows {
                    let (h, pdf_pending) = row?;
                    if let Some((doc_id, text)) = pdf_pending {
                        pending_pdfs.push((text_hits.len(), doc_id, text));
                    }
                    text_hits.push(h);
                }
                if !pending_pdfs.is_empty() {
                    let doc_ids: Vec<i64> =
                        pending_pdfs.iter().map(|(_, doc_id, _)| *doc_id).collect();
                    let spans_by_doc = content::pages_for_documents(snapshot, &doc_ids)?;
                    let mut norm_buf = String::new();
                    for (hit_idx, doc_id, text) in pending_pdfs {
                        // Attach the page only for a stamped PDF and a same-page match.
                        let spans = spans_by_doc.get(&doc_id).map_or(&[][..], Vec::as_slice);
                        if let Some((number, page, match_pos)) =
                            content::matching_page_in_spans_with_buf(
                                spans,
                                &text,
                                &[&q],
                                &mut norm_buf,
                            )
                        {
                            text_hits[hit_idx].pdf_page = Some(number);
                            text_hits[hit_idx].snippet =
                                Some(short_snippet_at(page, Some(match_pos)));
                        } else {
                            text_hits[hit_idx].snippet = Some(short_snippet(&text, &q));
                        }
                    }
                }
            }
        }
        let mut hits = match mode {
            Mode::Name => name_hits,
            Mode::Text => text_hits,
            Mode::All => fuse_lexical_hits(
                name_hits,
                text_hits,
                lumen_domain::SearchSort::Relevance,
                lex_limit,
            ),
            Mode::Semantic => Vec::new(),
        };
        append_semantic_hits(snapshot, query, mode, limit, model, &mut hits)?;
        hits.truncate(limit);
        Ok((version, hits))
    };
    let (version, hits) = if matches!(mode, Mode::All | Mode::Text) {
        diagnose::read_snapshot(conn, run)?
    } else {
        run(conn)?
    };
    if let Some(version) = version {
        // A concurrent item change may obsolete in-memory name hits while
        // computing names or combining them with text. Read the current view.
        if Some(version) != name_fast::name_generation(conn)? {
            return search_with_names(conn, query, mode, limit, model, None);
        }
    }
    Ok(hits)
}

fn is_exact_filename_hit(hit: &Hit, q_norm: &str) -> bool {
    if hit.matched_by != "name" || q_norm.is_empty() {
        return false;
    }
    if norm(&hit.name) == q_norm {
        return true;
    }
    Path::new(&hit.name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| !stem.is_empty() && norm(stem) == q_norm)
}

fn append_semantic_hits(
    conn: &Connection,
    query: &str,
    mode: Mode,
    limit: usize,
    model: Option<ModelBackend<'_>>,
    hits: &mut Vec<Hit>,
) -> Result<()> {
    if !matches!(mode, Mode::Semantic | Mode::All) {
        return Ok(());
    }
    let Some(model) = model else {
        if mode == Mode::Semantic {
            bail!("semantic mode requires a local model helper");
        }
        return Ok(());
    };
    if mode == Mode::Semantic {
        if hits.len() >= limit {
            return Ok(());
        }
        let mut seen: std::collections::HashSet<_> =
            hits.iter().map(|hit| hit.path.clone()).collect();
        for hit in semantic::search(conn, query, limit, model)? {
            if seen.insert(hit.path.clone()) {
                hits.push(hit);
            }
            if hits.len() == limit {
                break;
            }
        }
        return Ok(());
    }

    // Mode::All with an active semantic model: fuse lexical and dense semantic hits
    // via Reciprocal Rank Fusion (`semantic::fuse_hybrid_rrf`) even when lexical hits
    // already fill `limit`, while keeping exact filename matches pinned at the top.
    let sem_limit = limit.saturating_mul(2).clamp(limit, 100);
    let semantic_hits = semantic::search(conn, query, sem_limit, model)?;
    if semantic_hits.is_empty() {
        hits.truncate(limit);
        return Ok(());
    }
    if hits.is_empty() {
        *hits = semantic_hits;
        hits.truncate(limit);
        return Ok(());
    }

    let q_norm = norm(query.trim());
    let lexical = std::mem::take(hits);
    let mut pinned_exact = Vec::new();
    let mut rest_lexical = Vec::with_capacity(lexical.len());
    for hit in lexical {
        if is_exact_filename_hit(&hit, &q_norm) {
            pinned_exact.push(hit);
        } else {
            rest_lexical.push(hit);
        }
    }

    if pinned_exact.is_empty() {
        *hits =
            semantic::fuse_hybrid_rrf(rest_lexical, semantic_hits, limit, semantic::DEFAULT_RRF_K);
        return Ok(());
    }

    let mut pinned_index = std::collections::HashMap::with_capacity(pinned_exact.len());
    for (idx, hit) in pinned_exact.iter().enumerate() {
        pinned_index.insert(hit.path.clone(), idx);
    }
    let mut rest_semantic = Vec::with_capacity(semantic_hits.len());
    for sem in semantic_hits {
        if let Some(&idx) = pinned_index.get(&sem.path) {
            let pinned = &mut pinned_exact[idx];
            if pinned.snippet.is_none() {
                pinned.snippet = sem.snippet;
            }
            if pinned.pdf_page.is_none() {
                pinned.pdf_page = sem.pdf_page;
            }
        } else {
            rest_semantic.push(sem);
        }
    }

    pinned_exact.truncate(limit);
    let remaining = limit.saturating_sub(pinned_exact.len());
    if remaining > 0 {
        let fused = semantic::fuse_hybrid_rrf(
            rest_lexical,
            rest_semantic,
            remaining,
            semantic::DEFAULT_RRF_K,
        );
        pinned_exact.extend(fused);
    }
    *hits = pinned_exact;
    Ok(())
}

/// Return complete saved scope rules only. Older or malformed indexes have no
/// authority to provide defaults for an exact-scope rebuild.
pub fn saved_index_scope(conn: &Connection) -> Result<Option<Scope>> {
    let stored: Option<String> = conn
        .query_row("SELECT value FROM info WHERE key='scope'", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(stored
        .as_deref()
        .and_then(|scope| serde_json::from_str::<Scope>(scope).ok())
        .filter(|scope| {
            !scope.roots.is_empty()
                && scope
                    .roots
                    .iter()
                    .chain(&scope.allow)
                    .chain(&scope.deny)
                    .all(|path| {
                        path.is_absolute()
                            && !path
                                .components()
                                .any(|part| part == std::path::Component::ParentDir)
                    })
        }))
}

fn compute_catalog_shard(conn: &Connection, key: CatalogStatusKey) -> Result<CachedCatalogShard> {
    let scan_report: serde_json::Value = serde_json::from_str(&key.scan)?;
    let (items, unverified) = conn.query_row(
        "SELECT
             (SELECT count(*) FROM item WHERE availability<>'unverified'),
             (SELECT count(*) FROM item WHERE availability='unverified')",
        [],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
    )?;
    Ok(CachedCatalogShard {
        key,
        scan_report,
        items,
        unverified,
    })
}

fn compute_content_shard(conn: &Connection, key: ContentStatusKey) -> Result<CachedContentShard> {
    let documents: i64 = conn.query_row(
        "SELECT count(*) FROM document d CROSS JOIN item i ON i.id=d.id WHERE i.availability<>'unverified'",
        [],
        |r| r.get(0),
    )?;
    let mut content = serde_json::to_value(content::coverage(conn)?)?;
    content["image_ocr"] = saved_index_scope(conn)?
        .is_some_and(|scope| scope.image_ocr)
        .into();
    Ok(CachedContentShard {
        key,
        documents,
        content,
    })
}

fn compute_images_shard(conn: &Connection, key: ImagesStatusKey) -> Result<CachedImagesShard> {
    let images = serde_json::to_value(image_search::coverage(conn)?)?;
    Ok(CachedImagesShard { key, images })
}

fn compute_semantic_shard(
    conn: &Connection,
    key: SemanticStatusKey,
) -> Result<CachedSemanticShard> {
    let mut scratch = serde_json::json!({});
    semantic::add_status(conn, &mut scratch)?;
    Ok(CachedSemanticShard {
        key,
        embeddings: scratch["embeddings"].take(),
        embedded_chunks: scratch["embedded_chunks"].take(),
        embedding_chunk_limit: scratch["embedding_chunk_limit"].take(),
        memory_tier: scratch["memory_tier"].take(),
        gemma: scratch["gemma"].take(),
    })
}

fn assemble_status_report(
    catalog: &CachedCatalogShard,
    content: &CachedContentShard,
    images: &CachedImagesShard,
    semantic: &CachedSemanticShard,
) -> serde_json::Value {
    let mut data = catalog.scan_report.clone();
    data["items"] = catalog.items.into();
    data["documents"] = content.documents.into();
    data["content"] = content.content.clone();
    data["images"] = images.images.clone();
    data["embeddings"] = semantic.embeddings.clone();
    data["embedded_chunks"] = semantic.embedded_chunks.clone();
    data["embedding_chunk_limit"] = semantic.embedding_chunk_limit.clone();
    data["memory_tier"] = semantic.memory_tier.clone();
    data["gemma"] = semantic.gemma.clone();
    data["unverified"] = catalog.unverified.into();
    data
}

pub fn status(conn: &Connection) -> Result<serde_json::Value> {
    let scan: String =
        conn.query_row("SELECT value FROM info WHERE key='scan'", [], |r| r.get(0))?;
    let catalog = compute_catalog_shard(
        conn,
        CatalogStatusKey {
            name_gen: String::new(),
            scan,
        },
    )?;
    let content = compute_content_shard(
        conn,
        ContentStatusKey {
            doc_gen: String::new(),
            name_gen: String::new(),
            scope: None,
        },
    )?;
    let images = compute_images_shard(
        conn,
        ImagesStatusKey {
            img_gen: String::new(),
            image_skip_count: 0,
            name_gen: String::new(),
            scope: None,
        },
    )?;
    let semantic = compute_semantic_shard(
        conn,
        SemanticStatusKey {
            vec_gen: String::new(),
            scope: None,
            gemma_pending_model: None,
            has_unprepared_doc: false,
        },
    )?;
    Ok(assemble_status_report(
        &catalog, &content, &images, &semantic,
    ))
}

pub fn status_with_scope(conn: &Connection, include_scope: bool) -> Result<serde_json::Value> {
    let report = status(conn)?;
    attach_scope(conn, report, include_scope)
}

/// Report catalog status with local OpenAI semantic coverage.
///
/// Offline, missing-socket, or misconfigured endpoints degrade to read-only
/// stored coverage or pending status without failing `lumen status`.
pub fn status_with_local_openai(
    conn: &Connection,
    config: &LocalOpenAiConfig,
) -> Result<serde_json::Value> {
    let (model_id, dimensions, coverage) = semantic::local_openai_status_coverage(conn, config)?;
    let mut report = status(conn)?;
    let coverage_json = serde_json::to_value(&coverage)?;
    report["gemma"] = coverage_json.clone();
    report["local_openai"] = serde_json::json!({
        "model_id": model_id,
        "dimensions": dimensions,
        "coverage": coverage_json,
    });
    Ok(report)
}

fn find_excerpt_anchor(text: &str, needle: &str) -> Option<usize> {
    find_normalized_match(text, needle)
}

fn excerpt_window(
    text: &str,
    query: Option<&str>,
    snippet: Option<&str>,
    max_chars: usize,
) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let budget = max_chars.clamp(400, 3200);
    if trimmed.chars().count() <= budget {
        return Some(trimmed.to_owned());
    }

    let clean_snippet = snippet
        .map(|s| s.trim_matches(|c: char| c.is_whitespace() || c == '…' || c == '.'))
        .filter(|s| !s.is_empty());
    let anchor = clean_snippet
        .and_then(|s| {
            text.find(s).or_else(|| {
                let prefix: String = s.chars().take(48).collect();
                (prefix.chars().count() >= 6)
                    .then(|| text.find(&prefix))
                    .flatten()
            })
        })
        .or_else(|| {
            query
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .and_then(|q| {
                    find_excerpt_anchor(text, q).or_else(|| {
                        q.split_whitespace()
                            .find(|w| w.chars().count() >= 2)
                            .and_then(|w| find_excerpt_anchor(text, w))
                    })
                })
        })
        .unwrap_or(0);

    let before_target = budget / 3;
    let mut start = text[..anchor]
        .char_indices()
        .rev()
        .nth(before_target.saturating_sub(1))
        .map_or(0, |(idx, _)| idx);
    let mut chars_before = text[start..anchor].chars().count();
    if start > 0
        && let Some(rel) = text[start..anchor]
            .char_indices()
            .take(160)
            .find_map(|(i, c)| (c == '\n').then_some(i))
    {
        let snapped = start + rel + 1;
        if snapped <= anchor {
            start = snapped;
            chars_before = text[start..anchor].chars().count();
        }
    }

    let after_budget = budget.saturating_sub(chars_before);
    let mut end = text[anchor..]
        .char_indices()
        .nth(after_budget)
        .map_or(text.len(), |(idx, _)| anchor + idx);
    if end < text.len()
        && let Some(rel) = text[anchor..end]
            .char_indices()
            .rev()
            .take(160)
            .find_map(|(i, c)| (c == '\n').then_some(i))
    {
        let anchor_min = anchor + text[anchor..].char_indices().nth(64).map_or(0, |(i, _)| i);
        if anchor + rel > anchor_min {
            end = anchor + rel;
        }
    }

    let window = text[start..end].trim();
    if window.is_empty() {
        return None;
    }
    let mut out = String::new();
    if start > 0 && !text[..start].trim().is_empty() {
        out.push_str("…\n");
    }
    out.push_str(window);
    if end < text.len() && !text[end..].trim().is_empty() {
        out.push_str("\n…");
    }
    Some(out)
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn scope_json_without_a_content_filter_keeps_defaults_and_round_trips_unchanged() {
        let legacy = r#"{"roots":["/Users/a"],"allow":[],"deny":[],"documents":true,"content_roots":["/Users/a/Docs"],"pdf_helper":null}"#;
        let scope: Scope = serde_json::from_str(legacy).unwrap();
        assert_eq!(scope.content_filter, ContentFilter::default());
        assert_eq!(serde_json::to_string(&scope).unwrap(), legacy);
        let partial: ContentFilter = serde_json::from_str(r#"{"enable_code":true}"#).unwrap();
        assert!(partial.enable_code && partial.enable_pdf && partial.enable_images);
        let roots = [PathBuf::from("/Users/a/tmp/Docs")];
        let filter = ContentFilter::default();
        // Noise is judged below the content root, which may itself sit under `tmp`.
        assert!(!filter.excludes(Path::new("/Users/a/tmp/Docs/x.md"), &roots));
        assert!(filter.excludes(Path::new("/Users/a/tmp/Docs/Build/x.md"), &roots));
        assert!(filter.excludes(Path::new("/Users/a/tmp/Docs/package-lock.json"), &roots));
        assert_eq!(
            filter.category(Path::new("/d/a.TXT")),
            Some(ContentCategory::Text)
        );
        for ext in ["doc", "xls", "ppt", "rtf"] {
            assert_eq!(
                filter.category(Path::new(&format!("/d/sample.{ext}"))),
                Some(ContentCategory::Docx),
                "{ext}"
            );
        }
        for ext in ["srt", "vtt"] {
            assert_eq!(
                filter.category(Path::new(&format!("/d/lecture.{ext}"))),
                Some(ContentCategory::Text),
                "{ext}"
            );
        }
        assert!(filter.excludes(Path::new("/Users/a/tmp/Docs/call.transcript.md"), &roots));
        for ai_dir in ["ComfyUI", "huggingface", "ModelScope", ".ollama", ".omlx"] {
            assert!(
                filter.excludes(
                    Path::new(&format!("/Users/a/tmp/Docs/{ai_dir}/notes.txt")),
                    &roots
                ),
                "{ai_dir}"
            );
        }
        assert_eq!(filter.category(Path::new("/d/a.swift")), None);
        assert_eq!(filter.category(Path::new("/d/a.bin")), None);
    }

    #[test]
    fn system_and_user_library_noise_leave_app_and_cloud_paths_traversable() {
        let scope = Scope::default();
        for path in [
            "/Library/Installer.db",
            "/usr/share/files",
            "/bin/etc",
            "/sbin/etc",
            "/opt/bin",
            "/System/Library/PrefPane",
            "/Users/example/Library/Application Support/program/file",
        ] {
            assert!(
                !scope.allows(Path::new(path)),
                "unexpected scoped path {path}"
            );
        }
        for path in [
            "/System",
            "/System/Applications/Preview.app",
            "/Applications/Lumen.app",
            "/Users/example/Library",
            "/Users/example/Library/CloudStorage/OneDrive/a.txt",
            "/Users/example/Library/Mobile Documents/com~apple~CloudDocs/a.txt",
        ] {
            assert!(scope.allows(Path::new(path)), "excluded {path}");
        }
        for path in ["/System", "/Users/example/Library"] {
            assert!(scope_ancestor(Path::new(path)));
        }
    }

    #[test]
    fn user_target_cookies_and_caches_are_allowed_while_build_and_library_paths_are_excluded() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-scope-narrow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let user_target = root.join("Documents/Q4/Target");
        let user_cookies = root.join("Documents/Recipes/Cookies");
        let user_caches = root.join("Documents/Caches");
        let cargo_proj = root.join("Projects/crate");
        let maven_proj = root.join("Projects/maven");
        for dir in [
            &user_target,
            &user_cookies,
            &user_caches,
            &cargo_proj.join("target"),
            &maven_proj.join("target"),
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(cargo_proj.join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
        fs::write(maven_proj.join("pom.xml"), "<project/>").unwrap();

        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        assert!(scope.allows(&user_target.join("plan.md")));
        assert!(scope.allows(&user_cookies.join("chocolate.md")));
        assert!(scope.allows(&user_caches.join("notes.md")));
        assert!(!scope.allows(&cargo_proj.join("target/debug/bin")));
        assert!(!scope.allows(&maven_proj.join("target/classes/App.class")));

        let default_scope = Scope::default();
        assert!(default_scope.allows(Path::new(
            "/Users/example/Library/CloudStorage/OneDrive/Recipes/Cookies/oatmeal.md"
        )));
        for blocked in [
            "/Users/example/Library/Caches/com.apple.Safari/cache.db",
            "/Users/example/Library/Cookies/Cookies.binarycookies",
            "/Users/example/Library/Keychains/login.keychain-db",
            "/Library/Caches/system.cache",
            "/Users/example/Documents/.secret/file.txt",
        ] {
            assert!(
                !default_scope.allows(Path::new(blocked)),
                "allowed {blocked}"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn short_text_query_scans_documents_instead_of_full_item_table() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-short-text-plan-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db = root.join("index.sqlite");
        fs::write(root.join("alpha.txt"), "普通开头段落。").unwrap();
        fs::write(root.join("方案文档.txt"), "这是临床方案正文。").unwrap();
        crate::scan(
            &db,
            &Scope {
                roots: vec![root.clone()],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let conn = open_read(&db).unwrap();
        let (stamp, state_join) = document_stamp_sql(&conn).unwrap();
        let plan_sql = format!(
            "EXPLAIN QUERY PLAN
             SELECT i.path,i.display,i.kind,i.availability,d.body,{stamp} AS document_stamp,d.id
             FROM document d CROSS JOIN item i ON i.id=d.id
             {state_join} WHERE ?1 IS NOT NULL AND instr(d.normalized,?2)>0
             AND i.availability<>'unverified' ORDER BY i.path LIMIT ?3"
        );
        let plan: Vec<String> = conn
            .prepare(&plan_sql)
            .unwrap()
            .query_map(rusqlite::params!["方案", "方案", 24], |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("SCAN d")),
            "expected SCAN d, got {plan:?}"
        );
        assert!(
            !plan.iter().any(|step| step.contains("SCAN i")),
            "unexpected full item table scan: {plan:?}"
        );
        drop(conn);

        let mut session = SearchSession::open(&db).unwrap();
        let hits = session.search("方案", Mode::Text, 24).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "方案文档.txt");
        drop(session);

        let large_prefix: String = (0..60)
            .map(|i| format!("前置章节内容段落第{i}行。\n"))
            .collect();
        let large_suffix: String = (0..60)
            .map(|i| format!("后续扩展章节第{i}行。\n"))
            .collect();
        let large_body = format!("{large_prefix}关键临床方案正文核心段落。\n{large_suffix}");
        let excerpt = excerpt_window(&large_body, Some("临床方案"), None, 1000).unwrap();
        assert!(excerpt.contains("关键临床方案正文核心段落"));
        assert!(excerpt.starts_with("…\n"));
        assert!(excerpt.ends_with("\n…"));
        assert!(excerpt.chars().count() <= 1010);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn excludes_python_venv_variants_site_packages_deleted_users_and_transient_files() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-opt-noise-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let custom_venv = root.join("LocalAI/runtimes/kokoro-tts");
        let named_venv = root.join("Projects/app/venv-py312");
        let normal = root.join("Projects/app/docs");
        for dir in [&custom_venv, &named_venv, &normal] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(custom_venv.join("pyvenv.cfg"), "home = /usr/bin\n").unwrap();
        fs::write(custom_venv.join("ht"), "haitian").unwrap();
        fs::write(named_venv.join("site.py"), "x").unwrap();
        fs::write(normal.join("contract.md"), "ok").unwrap();

        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        assert!(!scope.allows(&named_venv.join("site.py")));
        assert!(!scope.allows(&root.join("any/lib/python3.12/site-packages/spacy/lang/ht")));
        assert!(!scope.allows(&root.join("any/kanban.db-wal")));
        assert!(!scope.allows(&root.join("any/kanban.db-shm")));
        assert!(!scope.allows(&root.join("any/gateway.heartbeat")));
        assert!(!scope.allows(&root.join("any/~$预算表.xlsx")));
        assert!(scope.allows(&normal.join("contract.md")));
        assert!(scope.allows(&normal.join("Cargo.lock")));

        // Verify PEP 405 `pyvenv.cfg` stops directory traversal into custom-named venvs.
        let db = root.join("venv-test.sqlite");
        crate::scan(&db, &scope).unwrap();
        let reader = open_read(&db).unwrap();
        let leaked: i64 = reader
            .query_row(
                "SELECT count(*) FROM item WHERE path LIKE '%kokoro-tts/%' OR path LIKE '%kokoro-tts\\%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            leaked, 0,
            "custom-named pyvenv.cfg subtree must not be descended"
        );
        drop(reader);

        let default_scope = Scope::default();
        assert!(!default_scope.allows(Path::new("/Users/Deleted Users/old/Library/config")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn external_content_name_fts_has_no_duplicate_content_table_and_migrates_v4() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-v5-fts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db = root.join("index.sqlite");
        let file = root.join("季度合同.txt");
        fs::write(&file, "content").unwrap();
        crate::scan(
            &db,
            &Scope {
                roots: vec![root.clone()],
                ..Scope::default()
            },
        )
        .unwrap();
        let reader = open_read(&db).unwrap();
        let has_content_shadow: bool = reader
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='name_fts_content')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !has_content_shadow,
            "external-content name_fts must not duplicate rows in name_fts_content"
        );
        let hits = crate::search(&reader, "季度合同", Mode::Name, 5, None).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "季度合同.txt");
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn explicit_hidden_anchors_allow_non_credential_trees_and_hard_block_sensitive_dotfiles() {
        let default_scope = Scope::default();
        assert!(!default_scope.allows(Path::new("/Users/example/.custom-tool")));
        assert!(!default_scope.allows(Path::new("/Users/example/.custom-tool/bots")));
        assert!(!default_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/deliverables/file.pdf"
        )));
        assert!(
            !default_scope.is_hidden_traversal_ancestor(Path::new("/Users/example/.custom-tool"))
        );

        let content_scope = Scope {
            roots: vec![PathBuf::from("/")],
            content_roots: Some(vec![PathBuf::from("/Users/example/.custom-tool/bots")]),
            ..Scope::default()
        };
        assert!(
            content_scope.is_hidden_traversal_ancestor(Path::new("/Users/example/.custom-tool"))
        );
        assert!(content_scope.is_traversal_ancestor(Path::new("/Users/example/.custom-tool")));
        assert!(!content_scope.is_hidden_traversal_ancestor(Path::new("/Users/example")));
        assert!(
            !content_scope
                .is_hidden_traversal_ancestor(Path::new("/Users/example/.custom-tool/bots"))
        );
        assert!(content_scope.allows(Path::new("/Users/example/.custom-tool")));
        assert!(content_scope.allows(Path::new("/Users/example/.custom-tool/bots")));
        assert!(content_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/deliverables/file.pdf"
        )));
        assert!(!content_scope.allows(Path::new("/Users/example/.custom-tool/other.db")));
        assert!(!content_scope.allows(Path::new("/Users/example/.custom-tool/bots/.git/HEAD")));
        assert!(!content_scope.allows(Path::new("/Users/example/.custom-tool/bots/.env")));
        assert!(!content_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/.env.production"
        )));
        assert!(!content_scope.allows(Path::new("/Users/example/.custom-tool/bots/.DS_Store")));
        assert!(!content_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/.private/hidden.md"
        )));

        // Explicit roots or allow entries also unlock non-credential hidden subtrees.
        let root_scope = Scope {
            roots: vec![PathBuf::from("/Users/example/.custom-tool/bots")],
            ..Scope::default()
        };
        assert!(root_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/deliverables/file.pdf"
        )));
        assert!(!root_scope.allows(Path::new("/Users/example/.custom-tool/bots/.git/HEAD")));
        assert!(!root_scope.allows(Path::new("/Users/example/.custom-tool/bots/.env")));

        let allow_scope = Scope {
            roots: vec![PathBuf::from("/")],
            allow: vec![PathBuf::from("/Users/example/.custom-tool/bots")],
            ..Scope::default()
        };
        assert!(allow_scope.is_hidden_traversal_ancestor(Path::new("/Users/example/.custom-tool")));
        assert!(allow_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/deliverables/file.pdf"
        )));
        assert!(!allow_scope.allows(Path::new("/Users/example/.custom-tool/other.db")));

        // Adding a hidden content_root must not bypass Scope::allow restrictions.
        let restricted_allow_scope = Scope {
            roots: vec![PathBuf::from("/")],
            allow: vec![PathBuf::from("/Users/example/Documents")],
            content_roots: Some(vec![PathBuf::from("/Users/example/.custom-tool/bots")]),
            ..Scope::default()
        };
        assert!(!restricted_allow_scope.allows(Path::new("/Users/example/.custom-tool")));
        assert!(!restricted_allow_scope.allows(Path::new(
            "/Users/example/.custom-tool/bots/deliverables/file.pdf"
        )));

        // Credential, secret, VCS, and cache dotfiles remain hard-blocked even if explicitly named.
        for blocked in [
            "/Users/example/.ssh",
            "/Users/example/.SSH",
            "/Users/example/.aws",
            "/Users/example/.gnupg",
            "/Users/example/.kube",
            "/Users/example/.env",
            "/Users/example/.env.local",
            "/Users/example/project/.git",
            "/Users/example/.cargo",
            "/Users/example/.cache",
            "/Users/example/.Trash",
            "/Users/example/Library/Caches/.orca/bots",
            "/Users/example/Library/Keychains/.orca",
        ] {
            let explicit = Scope {
                roots: vec![PathBuf::from(blocked)],
                allow: vec![PathBuf::from(blocked)],
                content_roots: Some(vec![PathBuf::from(blocked)]),
                ..Scope::default()
            };
            assert!(
                !explicit.allows(Path::new(blocked)),
                "hard-blocked path was allowed: {blocked}"
            );
            assert!(
                !explicit.allows(&Path::new(blocked).join("secret.txt")),
                "hard-blocked child was allowed: {blocked}"
            );
            assert!(
                !explicit.is_hidden_traversal_ancestor(Path::new(blocked)),
                "hard-blocked path marked as traversal ancestor: {blocked}"
            );
            assert!(
                !explicit.is_traversal_ancestor(Path::new(blocked)),
                "hard-blocked path marked as traversal ancestor: {blocked}"
            );
        }
    }

    #[test]
    fn curated_coding_harnesses_allow_artifacts_and_exclude_internals() {
        assert_eq!(
            scope_paths::home_relative_tail(Path::new("/Users/example/.codex/skills")),
            Some(Path::new(".codex/skills"))
        );
        assert_eq!(
            scope_paths::home_relative_tail(Path::new("/private/var/folders/ab/c/.codex/skills")),
            None
        );
        assert_eq!(
            scope_paths::home_relative_tail(Path::new("/Users/Shared/.codex/skills")),
            None
        );
        assert_eq!(
            scope_paths::home_relative_tail(Path::new("/Users/Deleted Users/old/.codex/skills")),
            None
        );

        let scope = Scope::default();
        let allowed = [
            "/Users/example/.codex/skills/my-skill/SKILL.md",
            "/Users/example/.codex/worktrees/wt-1/src/main.rs",
            "/Users/example/.codex/attachments/img.png",
            "/Users/example/.codex/generated_images/out.png",
            "/Users/example/.codex/handoffs/note.md",
            "/Users/example/.codex/memories/mem.md",
            "/Users/example/.codex/memories_v2/mem.md",
            "/Users/example/.codex/private-notes/p.md",
            "/Users/example/.codex/visualizations/chart.html",
            "/Users/example/.codex/AGENTS.md",
            "/Users/example/.gemini/skills/s/SKILL.md",
            "/Users/example/.gemini/GEMINI.md",
            "/Users/example/.gemini/config/skills/s/SKILL.md",
            "/Users/example/.gemini/antigravity/brain/conv-1/plan.md",
            "/Users/example/.gemini/antigravity/knowledge/topic/overview.md",
            "/Users/example/.gemini/antigravity/scratch/draft.py",
            "/Users/example/.gemini/antigravity/skills/s/SKILL.md",
            "/Users/example/.gemini/antigravity/worktrees/w/a.rs",
            "/Users/example/.claude/projects/repo/session.jsonl",
            "/Users/example/.claude/skills/s/SKILL.md",
            "/Users/example/.claude/plans/plan.md",
            "/Users/example/.claude/commands/cmd.md",
            "/Users/example/.claude/agents/ag.md",
            "/Users/example/.claude/CLAUDE.md",
            "/Users/example/.orca/bots/deliverables/deck.pdf",
            "/Users/example/.dsh/profiles/a.yml",
            "/Users/example/.dsh/sessions/s.json",
            "/Users/example/.dsh/storages/d.txt",
            "/Users/example/.agents/skills/s/SKILL.md",
            "/Users/example/.cursor/rules/r.mdc",
            "/Users/example/.cursor/skills/s/SKILL.md",
            "/Users/example/.cursor/plans/p.md",
            "/Users/example/.codeium/windsurf/memories/m.md",
            "/Users/example/.codeium/windsurf/skills/s/SKILL.md",
            "/Users/example/.codeium/windsurf/rules/r.md",
            "/Users/example/.codeium/windsurf/plans/p.md",
            "/Users/example/.windsurf/memories/m.md",
            "/Users/example/.windsurf/skills/s/SKILL.md",
            "/Users/example/.windsurf/rules/r.md",
            "/Users/example/.windsurf/plans/p.md",
            "/Users/example/.continue/rules/r.md",
            "/Users/example/.continue/prompts/p.prompt",
            "/Users/example/.roo/rules/r.md",
            "/Users/example/.roo/modes/m.yaml",
            "/Users/example/.kiro/steering/s.md",
            "/Users/example/.kiro/specs/feature/req.md",
            "/Users/example/.config/opencode/agents/a.md",
            "/Users/example/.config/opencode/commands/c.md",
            "/Users/example/.config/opencode/skills/s/SKILL.md",
            "/Users/example/.config/opencode/plugins/p.ts",
            "/Users/example/.openclaw/skills/s/SKILL.md",
            "/Users/example/.Codex/SKILLS/case.md",
        ];
        for path in allowed {
            let p = Path::new(path);
            assert!(scope.allows(p), "expected allowed: {path}");
            assert!(
                !scope.is_traversal_ancestor(p),
                "unexpected ancestor: {path}"
            );
            assert!(
                !scope.is_sensitive_excluded(p),
                "unexpected sensitive: {path}"
            );
        }

        let ancestors = [
            "/Users/example/.codex",
            "/Users/example/.gemini",
            "/Users/example/.gemini/config",
            "/Users/example/.gemini/antigravity",
            "/Users/example/.claude",
            "/Users/example/.orca",
            "/Users/example/.dsh",
            "/Users/example/.agents",
            "/Users/example/.cursor",
            "/Users/example/.codeium",
            "/Users/example/.codeium/windsurf",
            "/Users/example/.windsurf",
            "/Users/example/.continue",
            "/Users/example/.roo",
            "/Users/example/.kiro",
            "/Users/example/.config",
            "/Users/example/.config/opencode",
            "/Users/example/.openclaw",
        ];
        for ancestor in ancestors {
            let p = Path::new(ancestor);
            assert!(
                scope.allows(p),
                "traversal ancestor must be traversable: {ancestor}"
            );
            assert!(
                scope.is_traversal_ancestor(p),
                "expected traversal ancestor: {ancestor}"
            );
            assert!(
                scope.is_hidden_traversal_ancestor(p),
                "expected hidden traversal ancestor: {ancestor}"
            );
        }

        // Explicitly listing a curated traversal ancestor as an anchor turns it into a visible root.
        let explicit_codex = Scope {
            roots: vec![PathBuf::from("/")],
            content_roots: Some(vec![PathBuf::from("/Users/example/.codex")]),
            ..Scope::default()
        };
        assert!(!explicit_codex.is_traversal_ancestor(Path::new("/Users/example/.codex")));
        assert!(!explicit_codex.is_hidden_traversal_ancestor(Path::new("/Users/example/.codex")));
        assert!(explicit_codex.allows(Path::new("/Users/example/.codex/notes.md")));
        assert!(!explicit_codex.allows(Path::new("/Users/example/.codex/auth.json")));

        let excluded = [
            "/Users/example/.codex/cache/x",
            "/Users/example/.codex/skills/.git/HEAD",
            "/Users/example/.codex/skills/.env",
            "/Users/example/.codex/skills/.DS_Store",
            "/Users/example/.gemini/antigravity/brain/conv-1/.system_generated/logs/transcript.jsonl",
            "/Users/example/.gemini/antigravity/conversations/c.pb",
            "/Users/example/.gemini/config/settings.json",
            "/Users/example/.claude/file-history/blob",
            "/Users/example/.config/gh/hosts.yml",
            "/Users/example/.codeium/windsurf/mcp_config.json",
            "/Users/example/dev/.codex/skills/SKILL.md",
            "/private/var/folders/tmp/.codex/skills/SKILL.md",
        ];
        for path in excluded {
            let p = Path::new(path);
            assert!(!scope.allows(p), "expected excluded: {path}");
            assert!(
                !scope.is_traversal_ancestor(p),
                "excluded path marked as traversal ancestor: {path}"
            );
        }
    }

    #[test]
    fn curated_macos_app_subtrees_and_explicit_library_anchor_symmetry() {
        let default_scope = Scope::default();

        let allowed = [
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg/file/2026-12/contract.pdf",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg/attach/a.png",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Library/Application Support/com.tencent.xinWeChat/2.0b2.0.9/abcd1234/Message/MessageTemp/chat99/File/spec.docx",
            "/Users/example/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/1688851234/Caches/Files/2026-12/deck.pptx",
            "/Users/example/Library/Group Containers/88L2Q4487U.WeWorkMac/Documents/plan.md",
            "/Users/example/Library/Containers/com.tencent.qq/Data/Documents/notes.txt",
            "/Users/example/Library/Containers/com.tencent.qq/Data/Library/Application Support/QQ/10001/nt_qq/nt_data/File/2026-12/archive.zip",
            "/Users/example/Library/Containers/com.alibaba.DingTalkMac/Data/Documents/report.xlsx",
            "/Users/example/Library/Containers/com.bytedance.feishu/Data/Documents/minutes.docx",
            "/Users/example/Library/Containers/com.larksuite.larkApp/Data/Documents/proposal.pdf",
        ];
        for path in allowed {
            let p = Path::new(path);
            assert!(default_scope.allows(p), "expected app path allowed: {path}");
            assert!(
                !default_scope.is_system_excluded(p),
                "system excluded: {path}"
            );
            assert!(
                !default_scope.is_sensitive_excluded(p),
                "sensitive excluded: {path}"
            );
            assert!(
                !default_scope.is_traversal_ancestor(p),
                "unexpected traversal ancestor: {path}"
            );
        }

        let app_ancestors = [
            "/Users/example/Library",
            "/Users/example/Library/Containers",
            "/Users/example/Library/Containers/com.tencent.xinWeChat",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Library/Application Support/com.tencent.xinWeChat/2.0b2.0.9/abcd1234/Message/MessageTemp/chat99",
            "/Users/example/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/1688851234/Caches",
            "/Users/example/Library/Group Containers",
            "/Users/example/Library/Group Containers/88L2Q4487U.WeWorkMac",
            "/Users/example/Library/Containers/com.tencent.qq/Data/Library/Application Support/QQ/10001/nt_qq/nt_data",
        ];
        for ancestor in app_ancestors {
            let p = Path::new(ancestor);
            assert!(
                default_scope.allows(p),
                "expected app ancestor traversable: {ancestor}"
            );
            assert!(
                default_scope.is_traversal_ancestor(p),
                "expected traversal ancestor: {ancestor}"
            );
        }

        let app_blocked = [
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/all_users/msg/file/x.pdf",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/db_storage/msg.db",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/db_storage/msg.db",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/cache/img.dat",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/temp/tmp.bin",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg/video/clip.mp4",
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg/file/.DS_Store",
            "/Users/example/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/1688851234/Caches/OtherCache/cache.db",
            "/Users/example/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/1688851234/Caches/Files/Keychains/login.keychain-db",
            "/Users/example/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/1688851234/Caches/Files/.git/HEAD",
            "/Users/example/Library/Containers/com.apple.Safari/Data/Documents/page.html",
            "/Users/example/Library/Caches/com.tencent.xinWeChat/cache.db",
        ];
        for path in app_blocked {
            assert!(
                !default_scope.allows(Path::new(path)),
                "expected app path blocked: {path}"
            );
        }

        // Explicit ~/Library/... anchor symmetry (content_roots / roots / allow)
        let xwechat_anchor = PathBuf::from(
            "/Users/example/Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files",
        );
        let custom_app_anchor = PathBuf::from("/Users/example/Library/Application Support/MyNotes");
        let explicit_lib = Scope {
            roots: vec![PathBuf::from("/")],
            content_roots: Some(vec![xwechat_anchor.clone(), custom_app_anchor.clone()]),
            ..Scope::default()
        };
        assert!(!explicit_lib.is_traversal_ancestor(&xwechat_anchor));
        assert!(!explicit_lib.is_traversal_ancestor(&custom_app_anchor));
        assert!(explicit_lib.is_traversal_ancestor(Path::new("/Users/example/Library")));
        assert!(
            explicit_lib
                .is_traversal_ancestor(Path::new("/Users/example/Library/Application Support"))
        );
        assert!(explicit_lib.allows(&custom_app_anchor.join("note.md")));
        assert!(explicit_lib.allows(&xwechat_anchor.join("wxid_123/custom/notes.md")));
        assert!(!explicit_lib.allows(&xwechat_anchor.join("wxid_123/db_storage/msg.db")));
        assert!(!explicit_lib.allows(&xwechat_anchor.join("wxid_123/Caches/cache.db")));
        assert!(!explicit_lib.allows(&custom_app_anchor.join("Caches/cache.db")));
        assert!(!explicit_lib.allows(&custom_app_anchor.join("Keychains/login.keychain-db")));
        assert!(!explicit_lib.allows(&custom_app_anchor.join("Cookies/cookies.db")));
        assert!(!explicit_lib.allows(&custom_app_anchor.join(".private/secret.md")));
        assert!(!explicit_lib.allows(Path::new("/Users/example/Library/Caches/x.db")));
        assert!(!explicit_lib.allows(Path::new(
            "/Users/example/Library/Application Support/OtherApp/secret.plist"
        )));

        // Explicitly naming ~/Library or /System keeps the root traversal-only while unlocking non-sensitive subtrees.
        let library_root_scope = Scope {
            roots: vec![PathBuf::from("/Users/example/Library")],
            ..Scope::default()
        };
        assert!(library_root_scope.is_traversal_ancestor(Path::new("/Users/example/Library")));
        assert!(library_root_scope.allows(Path::new(
            "/Users/example/Library/Application Support/program/file"
        )));
        assert!(!library_root_scope.allows(Path::new("/Users/example/Library/Caches/x.db")));
        assert!(!library_root_scope.allows(&xwechat_anchor.join("wxid_123/db_storage/msg.db")));

        let system_root_scope = Scope {
            roots: vec![PathBuf::from("/System")],
            ..Scope::default()
        };
        assert!(system_root_scope.is_traversal_ancestor(Path::new("/System")));
        assert!(system_root_scope.allows(Path::new("/System/Library/Fonts/Helvetica.ttc")));
        assert!(!system_root_scope.allows(Path::new("/System/Library/Caches/x.db")));

        // Explicitly naming WeWork Caches (without /Files) must not unlock Caches/OtherCache.
        let wework_caches = PathBuf::from(
            "/Users/example/Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/1688851234/Caches",
        );
        let wework_caches_scope = Scope {
            roots: vec![PathBuf::from("/")],
            content_roots: Some(vec![wework_caches.clone()]),
            ..Scope::default()
        };
        assert!(!wework_caches_scope.allows(&wework_caches.join("OtherCache/cache.db")));
        assert!(wework_caches_scope.allows(&wework_caches.join("Files/doc.pdf")));
    }

    #[test]
    fn hard_credential_filename_guard_blocks_dot_and_library_only() {
        let credential_names = [
            "auth.json",
            "AUTH.JSON",
            "auth.json.lock",
            "auth.lock",
            "oauth_creds.json",
            "google_accounts.json",
            "credentials.json",
            "credentials.yaml",
            "credentials.yml",
            "secrets.json",
            "secrets.yaml",
            "secrets.yml",
            "id_rsa",
            "id_ed25519",
            "id_ecdsa",
            "id_dsa",
            "mcp-oauth-tokens",
            "mcp-oauth-tokens-v2.json",
            "client.pem",
            "Cert.PEM",
            "signing.key",
            "bundle.p12",
            "export.pfx",
            "passwords.kdbx",
        ];
        let explicit = Scope {
            roots: vec![PathBuf::from("/")],
            content_roots: Some(vec![
                PathBuf::from("/Users/example/.codex"),
                PathBuf::from("/Users/example/.gemini"),
                PathBuf::from("/Users/example/.orca/bots"),
                PathBuf::from("/Users/example/Library/Containers/com.tencent.qq/Data/Documents"),
            ]),
            ..Scope::default()
        };
        for name in credential_names {
            for base in [
                "/Users/example/.codex",
                "/Users/example/.codex/skills",
                "/Users/example/.gemini",
                "/Users/example/.orca/bots",
                "/Users/example/Library/Containers/com.tencent.qq/Data/Documents",
            ] {
                let p = Path::new(base).join(name);
                assert!(
                    is_sensitive_credential_file(&p),
                    "credential guard missed {}",
                    p.display()
                );
                assert!(
                    !explicit.allows(&p),
                    "credential file was allowed: {}",
                    p.display()
                );
                assert!(
                    explicit.is_sensitive_excluded(&p),
                    "credential file not sensitive-excluded: {}",
                    p.display()
                );
            }

            // Normal non-hidden, non-Library project/document paths are never blocked.
            let normal_dev = Path::new("/Users/example/dev/app").join(name);
            assert!(
                !is_sensitive_credential_file(&normal_dev),
                "normal dev file blocked: {}",
                normal_dev.display()
            );
            assert!(
                explicit.allows(&normal_dev),
                "normal dev file excluded: {}",
                normal_dev.display()
            );
        }
    }

    #[test]
    fn default_seed_paths_respects_root_and_allow_guards_and_expands_curated_dirs() {
        assert!(Scope::default().default_seed_paths().is_empty());
        assert!(
            Scope {
                roots: vec![PathBuf::from("/Users/example")],
                ..Scope::default()
            }
            .default_seed_paths()
            .is_empty()
        );
        assert!(
            Scope {
                roots: vec![PathBuf::from("/")],
                allow: vec![PathBuf::from("/Users/example/Documents")],
                ..Scope::default()
            }
            .default_seed_paths()
            .is_empty()
        );

        let fake_home = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-seed-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&fake_home);
        let codex_skills = fake_home.join(".codex/skills");
        let codex_agents = fake_home.join(".codex/AGENTS.md");
        let wechat_file = fake_home.join(
            "Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg/file",
        );
        let wechat_all_users = fake_home.join(
            "Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/all_users/msg/file",
        );
        let wework_files = fake_home.join(
            "Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/p1/Caches/Files",
        );
        let wework_other = fake_home.join(
            "Library/Containers/com.tencent.WeWorkMac/Data/Documents/Profiles/p1/Caches/Other",
        );
        for dir in [
            &codex_skills,
            &wechat_file,
            &wechat_all_users,
            &wework_files,
            &wework_other,
        ] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(&codex_agents, "# agents\n").unwrap();
        fs::write(fake_home.join(".codex/auth.json"), "{}").unwrap();

        let seeds = scope_paths::collect_default_seed_paths_under(&fake_home, |_| true, |_| false);
        assert!(seeds.contains(&codex_skills));
        assert!(seeds.contains(&codex_agents));
        assert!(seeds.contains(&wechat_file));
        assert!(seeds.contains(&wework_files));
        assert!(!seeds.contains(&wechat_all_users));
        assert!(!seeds.contains(&wework_other));
        assert!(!seeds.contains(&fake_home.join(".codex/auth.json")));

        fs::remove_dir_all(fake_home).unwrap();
    }

    #[test]
    fn exclusive_writer_lease_rejects_concurrent_holder_with_would_block() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-lease-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db = root.join("index.sqlite");

        let (conn, lease) = open_write(&db, true).unwrap();
        let err = match open_write(&db, true) {
            Ok(_) => panic!("second exclusive open_write must fail while lease is held"),
            Err(err) => err,
        };
        let msg = err.to_string();
        assert!(msg.contains("index writer lease"), "unexpected msg: {msg}");
        assert!(
            err.chain().any(|cause| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|io| io.kind() == std::io::ErrorKind::WouldBlock)
            }),
            "expected WouldBlock in error chain: {err:#}"
        );

        drop(lease);
        drop(conn);
        let (reacquired, lease2) = open_write(&db, true).unwrap();
        drop(lease2);
        drop(reacquired);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn child_prefix_bounds_and_absolute_preserve_roots_and_boundaries() {
        let bounds = child_prefix_bounds("/Users/alice/docs/");
        assert!(bounds.iter().any(|(lo, hi)| {
            "/Users/alice/docs/file.txt" >= lo.as_str()
                && "/Users/alice/docs/file.txt" < hi.as_str()
                && !("/Users/alice/docs2/file.txt" >= lo.as_str()
                    && "/Users/alice/docs2/file.txt" < hi.as_str())
        }));
        #[cfg(windows)]
        {
            let win_bounds = child_prefix_bounds(r"C:\Users\alice\docs\");
            assert!(win_bounds.iter().any(|(lo, hi)| {
                r"C:\Users\alice\docs\file.txt" >= lo.as_str()
                    && r"C:\Users\alice\docs\file.txt" < hi.as_str()
                    && !(r"C:\Users\alice\docs2\file.txt" >= lo.as_str()
                        && r"C:\Users\alice\docs2\file.txt" < hi.as_str())
                    && !(r"C:\Users\alice\docs_other\file.txt" >= lo.as_str()
                        && r"C:\Users\alice\docs_other\file.txt" < hi.as_str())
            }));
            assert!(is_volume_root(Path::new(r"C:\")));
            assert!(!is_volume_root(Path::new(r"C:\Windows")));
            assert_eq!(
                absolute(Path::new(r"C:\Users\alice\..\bob\")).unwrap(),
                PathBuf::from(r"C:\Users\bob")
            );
            assert_eq!(absolute(Path::new(r"C:\")).unwrap(), PathBuf::from(r"C:\"));
        }
        assert!(is_volume_root(Path::new("/")));
        assert!(!is_volume_root(Path::new("/Users")));
    }

    #[test]
    fn inv24_open_write_adds_missing_mtime_before_install_generation() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-inv24-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let db = root.join("index.sqlite");

        // Initialize a real v5 catalog, then strip mtime + generation triggers/buckets to
        // reproduce an older v5 catalog before mtime and generation buckets existed.
        let (seed, _) = open_write(&db, false).unwrap();
        seed.execute_batch(
            "DROP TRIGGER IF EXISTS item_name_generation_update;
             DROP TRIGGER IF EXISTS img_generation_image_embedding_insert;
             DROP TRIGGER IF EXISTS image_skip_moved;
             DROP INDEX IF EXISTS item_image_mtime;
             DELETE FROM info WHERE key IN ('name_generation','doc_generation','vec_generation','img_generation');
             ALTER TABLE item DROP COLUMN mtime;",
        )
        .unwrap();
        assert!(!name_fast::has_mtime(&seed).unwrap());
        assert!(!name_fast::has_generation_buckets(&seed).unwrap());
        drop(seed);

        let (conn, _) = open_write(&db, false).unwrap();
        assert!(name_fast::has_mtime(&conn).unwrap());
        assert!(name_fast::has_generation_buckets(&conn).unwrap());
        conn.execute_batch(
            "INSERT INTO item VALUES(1,'/scope/a.txt','a.txt','file','local','a.txt','','','/scope/a.txt',10);
             UPDATE item SET mtime=20 WHERE id=1;",
        )
        .unwrap();
        assert_eq!(name_fast::name_generation(&conn).unwrap(), Some(2));
        drop(conn);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inv25_multi_lane_search_shares_wal_snapshot_and_preserves_caller_tx() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-inv25-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("alpha.txt"), "alpha needle body").unwrap();
        fs::write(docs.join("beta.txt"), "beta needle body").unwrap();
        let db = root.join("index.sqlite");
        scan(
            &db,
            &Scope {
                roots: vec![docs],
                documents: true,
                ..Scope::default()
            },
        )
        .unwrap();

        let reader = open_read(&db).unwrap();
        let mut fast = name_fast::NameFast::new(&db, &reader);
        diagnose::snapshot_tests::start_benign_writes(&reader, &db);
        let text_hits = search_with_names(&reader, "ne", Mode::Text, 10, None, None).unwrap();
        assert_eq!(text_hits.len(), 2);
        let all_hits =
            search_with_names(&reader, "needle", Mode::All, 10, None, Some(&mut fast)).unwrap();
        assert_eq!(all_hits.len(), 2);
        assert!(diagnose::snapshot_tests::stop_benign_writes(&reader) > 0);
        drop(fast);

        // Active caller transaction must stay open and remain pinned to its snapshot.
        let writer = Connection::open(&db).unwrap();
        let tx = reader.unchecked_transaction().unwrap();
        assert!(!tx.is_autocommit());
        assert_eq!(
            search_with_names(&tx, "needle", Mode::Text, 10, None, None)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            search_with_names(&tx, "alpha", Mode::All, 10, None, None)
                .unwrap()
                .len(),
            1
        );
        assert!(!tx.is_autocommit());

        writer
            .execute(
                "UPDATE item SET availability='unverified' WHERE display='alpha.txt'",
                [],
            )
            .unwrap();
        // Caller's pinned transaction still sees the pre-update snapshot across both lanes.
        assert_eq!(
            search_with_names(&tx, "alpha", Mode::All, 10, None, None)
                .unwrap()
                .len(),
            1
        );
        assert!(!tx.is_autocommit());
        tx.rollback().unwrap();

        assert!(
            search_with_names(&reader, "alpha", Mode::All, 10, None, None)
                .unwrap()
                .is_empty()
        );
        drop(writer);
        drop(reader);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inv26_short_snippet_and_excerpt_anchor_cover_large_docs_and_nfkc() {
        // Match past 8,192 chars (short_snippet) and past 262,144 chars (find_excerpt_anchor).
        let deep_text = format!("{}DEEP_CASE_ANCHOR tail", "a".repeat(300_000));
        assert_eq!(
            find_excerpt_anchor(&deep_text, "deep_case_anchor"),
            Some(300_000)
        );
        let deep_snip = short_snippet(&deep_text, "deep_case_anchor");
        assert!(deep_snip.contains("DEEP_CASE_ANCHOR"));

        // NFKC ligature, fullwidth, combining accent, one-dot-leader, and halfwidth katakana voiced mark.
        let padding = "中".repeat(9_000);
        let nfkc_cases = [
            ("\u{FB01}le_report", "file_report", "\u{FB01}le_report"),
            ("\u{FB01}le_report", "ile_report", "\u{FB01}le_report"),
            ("ＦＵＬＬＷＩＤＴＨ", "fullwidth", "ＦＵＬＬＷＩＤＴＨ"),
            ("RE\u{301}SUME\u{301}", "résumé", "RE\u{301}SUME\u{301}"),
            ("foo\u{2024}pdf", "foo.pdf", "foo\u{2024}pdf"),
            ("ｶﾞｲﾄﾞ", "ガイド", "ｶﾞｲﾄﾞ"),
        ];
        for (raw, query, expected_prefix) in nfkc_cases {
            let doc = format!("{padding} {raw} suffix");
            let pos = find_excerpt_anchor(&doc, query)
                .unwrap_or_else(|| panic!("missing anchor for {query:?} in {raw:?}"));
            assert!(doc.is_char_boundary(pos));
            assert!(
                doc[pos..].starts_with(expected_prefix),
                "unexpected anchor slice for {query:?}: {:?}",
                &doc[pos..pos + expected_prefix.len().min(doc.len() - pos)]
            );
            let snip = short_snippet(&doc, query);
            assert!(
                snip.contains(expected_prefix),
                "snippet {snip:?} missed {expected_prefix:?} for {query:?}"
            );
        }

        // Cross-chunk match right around ~16 KiB boundary.
        let boundary_doc = format!("{}RE\u{301}SUME\u{301} end", "Ω".repeat(8190));
        let pos = find_excerpt_anchor(&boundary_doc, "résumé").unwrap();
        assert!(boundary_doc.is_char_boundary(pos));
        assert!(boundary_doc[pos..].starts_with("RE\u{301}SUME\u{301}"));

        // Bounded non-matching 2 MiB document scan returns None cleanly.
        let huge_miss = "α".repeat((MAX_DOCUMENT as usize) / 2);
        assert_eq!(find_excerpt_anchor(&huge_miss, "nonexistent_needle"), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_scope_exclusions_appdata_start_menu_and_im_folders() {
        let default_scope = Scope::default();
        assert!(default_scope.unspecified());

        for blocked in [
            r"C:\Windows\System32\cmd.exe",
            r"C:\Recovery\WindowsRE\winre.wim",
            r"C:\PerfLogs\Admin\trace.etl",
            r"C:\$Recycle.Bin\S-1-5-21\item",
            r"C:\System Volume Information\IndexerVolumeGuid",
            r"C:\ProgramData\Package Cache\foo.msi",
            r"C:\Users\alice\AppData\Local\Temp\tmp.bin",
            r"C:\Users\alice\AppData\Local\CrashDumps\app.dmp",
            r"C:\Users\alice\AppData\Local\Microsoft\Windows\INetCache\a.dat",
            r"C:\Users\alice\AppData\Local\Microsoft\Windows\WebCache\WebCacheV01.dat",
            r"C:\Users\alice\AppData\Roaming\Microsoft\Protect\S-1-5-21\key",
            r"C:\Users\alice\AppData\Local\Microsoft\Credentials\cred",
            r"C:\Users\alice\AppData\Roaming\Microsoft\Credentials\cred",
            r"C:\Users\alice\AppData\Local\Microsoft\Vault\vault.vcrd",
            r"C:\Users\alice\AppData\Local\CustomApp\cache.db",
            r"C:\Users\alice\Documents\WeChat Files\All Users\cfg",
            r"C:\Users\alice\Documents\WeChat Files\wxid_1\Msg\MSG0.db",
            r"C:\Users\alice\Documents\xwechat_files\wxid_1\db_storage\msg.db",
            r"C:\Users\alice\Documents\WXWork\16888\Cache\Image\thumb.jpg",
            r"C:\Users\alice\Documents\Tencent Files\10001\Msg3.0.db",
            r"\\server\share\secret.txt",
        ] {
            assert!(
                !default_scope.allows(Path::new(blocked)),
                "expected blocked: {blocked}"
            );
        }

        for ancestor in [
            r"C:\ProgramData",
            r"C:\ProgramData\Microsoft\Windows\Start Menu",
            r"C:\Users\alice\AppData",
            r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu",
            r"C:\Users\alice\Documents\WeChat Files\wxid_1\FileStorage",
            r"C:\Users\alice\Documents\xwechat_files\wxid_1\msg",
            r"C:\Users\alice\Documents\WXWork\16888\Cache",
            r"C:\Users\alice\Documents\Tencent Files\10001",
        ] {
            let p = Path::new(ancestor);
            assert!(default_scope.allows(p), "expected traversable: {ancestor}");
            assert!(
                default_scope.is_traversal_ancestor(p),
                "expected traversal ancestor: {ancestor}"
            );
        }

        for allowed in [
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Chrome.lnk",
            r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Code.lnk",
            r"C:\Users\alice\Documents\WeChat Files\wxid_1\FileStorage\File\2026-12\contract.pdf",
            r"C:\Users\alice\Documents\xwechat_files\wxid_1\msg\file\spec.docx",
            r"C:\Users\alice\Documents\xwechat_files\wxid_1\msg\attach\a.png",
            r"C:\Users\alice\Documents\WXWork\16888\Cache\File\deck.pptx",
            r"C:\Users\alice\Documents\Tencent Files\10001\FileRecv\notes.txt",
            r"C:\Users\alice\Documents\MyReport.docx",
        ] {
            let p = Path::new(allowed);
            assert!(default_scope.allows(p), "expected allowed: {allowed}");
            assert!(
                !default_scope.is_traversal_ancestor(p),
                "unexpected traversal ancestor: {allowed}"
            );
        }

        // Credential stores remain hard-blocked even if explicitly anchored, while
        // explicit Temp test roots remain overridable like /private/var on macOS.
        for hard_blocked in [
            r"C:\Users\alice\AppData\Roaming\Microsoft\Protect",
            r"C:\Users\alice\AppData\Local\Microsoft\Credentials",
            r"C:\Users\alice\AppData\Roaming\Microsoft\Credentials",
            r"C:\Users\alice\AppData\Local\Microsoft\Vault",
        ] {
            let explicit = Scope {
                roots: vec![PathBuf::from(hard_blocked)],
                allow: vec![PathBuf::from(hard_blocked)],
                content_roots: Some(vec![PathBuf::from(hard_blocked)]),
                ..Scope::default()
            };
            assert!(
                !explicit.allows(Path::new(hard_blocked)),
                "hard-blocked Windows store was allowed: {hard_blocked}"
            );
            assert!(
                !explicit.allows(&Path::new(hard_blocked).join("item.dat")),
                "hard-blocked Windows store child was allowed: {hard_blocked}"
            );
        }
        let temp_scope = Scope {
            roots: vec![PathBuf::from(
                r"C:\Users\alice\AppData\Local\Temp\lumen-test",
            )],
            ..Scope::default()
        };
        assert!(temp_scope.allows(Path::new(
            r"C:\Users\alice\AppData\Local\Temp\lumen-test\doc.txt"
        )));
        assert!(temp_scope.allows(Path::new(
            r"C:\Users\alice\AppData\Local\Temp\lumen-test\dev\app\auth.json"
        )));

        // Explicit UNC root permits scanning that share while default roots exclude it.
        let unc_scope = Scope {
            roots: vec![PathBuf::from(r"\\server\share")],
            ..Scope::default()
        };
        assert!(unc_scope.allows(Path::new(r"\\server\share\team\plan.docx")));
    }

    #[test]
    fn status_query_plans_and_session_cache_stay_exact_across_mutations() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-status-cache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("alpha.txt"), "alpha body").unwrap();
        let db = root.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        scan(&db, &scope).unwrap();

        let reader = open_read(&db).unwrap();
        let explain = |sql: &str| -> String {
            let mut stmt = reader
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            stmt.query_map([], |row| row.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let unv_plan = explain("SELECT count(*) FROM item WHERE availability='unverified'");
        assert!(
            unv_plan.contains("item_unverified"),
            "expected item_unverified partial index, got: {unv_plan}"
        );
        let doc_plan = explain(
            "SELECT count(*) FROM document d CROSS JOIN item i ON i.id=d.id WHERE i.availability<>'unverified'",
        );
        assert!(
            doc_plan.contains("SCAN d") && doc_plan.contains("SEARCH i"),
            "expected document-driven CROSS JOIN, got: {doc_plan}"
        );
        let content_plan = explain(
            "SELECT count(*)-count(j.stamp),count(j.stamp),count(*) FROM content_job j CROSS JOIN item i ON i.id=j.item_id WHERE i.availability IN ('local','provider_metadata_only')",
        );
        assert!(
            content_plan.contains("SCAN j") && content_plan.contains("SEARCH i"),
            "expected content_job-driven CROSS JOIN, got: {content_plan}"
        );

        let session = SearchSession::open(&db).unwrap();
        let s1 = session.status(true).unwrap();
        let expected1 = status_with_scope(&reader, true).unwrap();
        assert_eq!(s1, expected1);
        // Repeated call hits full status cache and matches exact DB state.
        let s2 = session.status(false).unwrap();
        assert_eq!(s2, status_with_scope(&reader, false).unwrap());

        // Mutating an item invalidates the cached item count cleanly.
        let writer = Connection::open(&db).unwrap();
        writer
            .execute(
                "UPDATE item SET availability='unverified' WHERE display='alpha.txt'",
                [],
            )
            .unwrap();
        let s3 = session.status(true).unwrap();
        assert_eq!(s3["unverified"], 1);
        assert_eq!(s3, status_with_scope(&reader, true).unwrap());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sharded_status_cache_isolates_vec_doc_img_and_catalog_invalidations() {
        let root = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-status-4shard-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("alpha.txt"), "alpha body text for shard testing").unwrap();
        let db = root.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        scan(&db, &scope).unwrap();
        index_content(&db, 10).unwrap();

        let reader = open_read(&db).unwrap();
        let session = SearchSession::open(&db).unwrap();

        // 1. Cold call populates all 4 shards once.
        let s1 = session.status(false).unwrap();
        assert_eq!(s1, status(&reader).unwrap());
        assert_eq!(
            session.status_shard_recompute_counts(),
            StatusShardRecomputeCounts {
                catalog: 1,
                content: 1,
                images: 1,
                semantic: 1,
            }
        );

        // 2. Repeated call hits full cache (0 recomputations).
        let s2 = session.status(true).unwrap();
        assert_eq!(s2, status_with_scope(&reader, true).unwrap());
        assert_eq!(
            session.status_shard_recompute_counts(),
            StatusShardRecomputeCounts {
                catalog: 1,
                content: 1,
                images: 1,
                semantic: 1,
            }
        );

        // 3. Mutate ONLY `vec_generation` (simulating embedding progress):
        //    catalog, content, and images MUST all hit cache; ONLY semantic recomputes!
        let writer = Connection::open(&db).unwrap();
        let doc_id: i64 = writer
            .query_row("SELECT id FROM document LIMIT 1", [], |r| r.get(0))
            .unwrap();
        writer
            .execute(
                "INSERT INTO semantic_chunk(document_id, start_byte, end_byte) VALUES(?1, 0, 10)",
                [doc_id],
            )
            .unwrap();
        let s3 = session.status(false).unwrap();
        assert_eq!(s3, status(&reader).unwrap());
        assert_eq!(
            session.status_shard_recompute_counts(),
            StatusShardRecomputeCounts {
                catalog: 1,
                content: 1,
                images: 1,
                semantic: 2,
            }
        );

        // 4. Mutate ONLY `image_skip` (or `img_generation`):
        //    catalog, content, and semantic MUST all hit cache; ONLY images recomputes!
        writer
            .execute(
                "INSERT INTO image_skip(id, model, stamp) VALUES(?1, 'siglip', '1:2:3:4:5')",
                [doc_id],
            )
            .unwrap();
        let s4 = session.status(false).unwrap();
        assert_eq!(s4, status(&reader).unwrap());
        assert_eq!(
            session.status_shard_recompute_counts(),
            StatusShardRecomputeCounts {
                catalog: 1,
                content: 1,
                images: 2,
                semantic: 2,
            }
        );

        // 5. Mutate ONLY `content_job` (`doc_generation` only):
        //    catalog, images, and semantic MUST all hit cache; ONLY content recomputes!
        writer
            .execute(
                "UPDATE content_job SET stamp=NULL WHERE item_id=?1",
                [doc_id],
            )
            .unwrap();
        let s5 = session.status(false).unwrap();
        assert_eq!(s5, status(&reader).unwrap());
        assert_eq!(s5["content"]["pending"], 1);
        assert_eq!(
            session.status_shard_recompute_counts(),
            StatusShardRecomputeCounts {
                catalog: 1,
                content: 2,
                images: 2,
                semantic: 2,
            }
        );

        // 6. Verify memory-tier SQLite PRAGMA scaling helper and live open_read.
        assert_eq!(
            read_sqlite_pragmas_for(MemoryTier::Low),
            (-8_000, 67_108_864)
        );
        assert_eq!(
            read_sqlite_pragmas_for(MemoryTier::Balanced),
            (-32_000, 268_435_456)
        );
        assert_eq!(
            read_sqlite_pragmas_for(MemoryTier::High),
            (-64_000, 536_870_912)
        );
        let (expected_cache, _expected_mmap) = read_sqlite_pragmas_for(memory_tier());
        let actual_cache: i64 = reader
            .pragma_query_value(None, "cache_size", |r| r.get(0))
            .unwrap();
        assert_eq!(actual_cache, expected_cache);

        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod test_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingAlloc;

    static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

    #[global_allocator]
    static GLOBAL: CountingAlloc = CountingAlloc;

    unsafe impl GlobalAlloc for CountingAlloc {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            unsafe { System.alloc(layout) }
        }

        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            unsafe { System.alloc_zeroed(layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            unsafe { System.realloc(ptr, layout, new_size) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    pub(crate) fn alloc_count() -> usize {
        ALLOC_COUNT.load(Ordering::Relaxed)
    }
}
