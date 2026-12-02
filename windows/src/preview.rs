//! Zero-hydration local document preview rendering and virtual origin resource registry.

use crate::protocol::PreviewPayload;
use crate::webview::{PREVIEW_ORIGIN, UI_ORIGIN};
use quick_xml::{
    XmlVersion, escape::resolve_xml_entity, events::Event, name::ResolveResult, reader::NsReader,
};
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::{CStr, c_char};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zip::{CompressionMethod, ZipArchive};

/// Maximum document byte size for text, Markdown, HTML, and delimited previews (`2 MiB`).
pub const MAX_DOCUMENT_BYTES: usize = lumen::MAX_DOCUMENT as usize;
/// Maximum image byte size (`16 MiB`).
pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum Office Open XML archive size (`16 MiB`).
pub const MAX_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;

const MAX_DELIMITED_ROWS: usize = 1500;
const MAX_DELIMITED_COLS: usize = 64;
const MAX_XML_DEPTH: usize = 128;
const MAX_DOCX_ENTRIES: usize = 4096;
const MAX_DOCX_MAIN_XML: u64 = 8 * 1024 * 1024;
const MAX_DOCX_RELS_XML: u64 = 256 * 1024;
const MAX_DOCX_TOTAL_XML: u64 = 16 * 1024 * 1024;
const MAX_DOCX_ATTACHMENTS: usize = 32;
const MAX_DOCX_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_DOCX_TOTAL_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_HIGHLIGHT_MARKS: usize = 200;
const MAX_REGISTRY_ENTRIES: usize = 256;
const MAX_REGISTRY_BYTES: usize = 64 * 1024 * 1024;

/// Win32 `FILE_ATTRIBUTE_REPARSE_POINT`.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
/// Win32 `FILE_ATTRIBUTE_OFFLINE`.
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_OPEN`.
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`.
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// Win32 `IO_REPARSE_TAG_CLOUD` base tag.
pub const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
/// Win32 `IO_REPARSE_TAG_CLOUD_MASK`.
pub const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0xFFFF_0FFF;
/// Win32 `IO_REPARSE_TAG_ONEDRIVE`.
pub const IO_REPARSE_TAG_ONEDRIVE: u32 = 0x8000_0021;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
#[cfg(target_os = "macos")]
const DARWIN_SF_DATALESS: u32 = 0x4000_0000;

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

unsafe extern "C" {
    fn lumen_preview_xlsx_json(bytes: *const u8, len: usize) -> *mut c_char;
    fn lumen_string_free(string: *mut c_char);
}

/// Outcome of rendering a non-hydrating local document preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewOutcome {
    Ready(PreviewPayload),
    Placeholder {
        name: String,
        path: String,
        provider: String,
    },
    Unavailable {
        path: String,
        reason: String,
    },
}

/// Pre-open eligibility result for zero-hydration preview gating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewEligibility {
    Resident,
    Placeholder { provider: String },
    Rejected(String),
}

/// Lifecycle outcome emitted by explicit user-triggered cloud placeholder hydration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HydrationEvent {
    Progress(Option<u8>),
    Completed,
    Cancelled,
    Failed(String),
}

/// In-memory registry serving token-scoped preview HTML/asset bytes over `PREVIEW_ORIGIN`.
#[derive(Clone, Debug, Default)]
pub struct PreviewResourceRegistry {
    entries: HashMap<String, (String, Vec<u8>)>,
    order: VecDeque<String>,
    total_bytes: usize,
}

impl PreviewResourceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn insert(&mut self, token: String, mime_type: String, bytes: Vec<u8>) {
        if let Some((_, old_bytes)) = self.entries.remove(&token) {
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes.len());
            if let Some(pos) = self.order.iter().position(|existing| existing == &token) {
                self.order.remove(pos);
            }
        }
        let incoming_len = bytes.len();
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_REGISTRY_ENTRIES
                || self.total_bytes.saturating_add(incoming_len) > MAX_REGISTRY_BYTES)
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, evicted)) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(incoming_len);
        self.order.push_back(token.clone());
        self.entries.insert(token, (mime_type, bytes));
    }

    pub fn get(&self, token: &str) -> Option<(&str, &[u8])> {
        self.entries
            .get(token)
            .map(|(mime, bytes)| (mime.as_str(), bytes.as_slice()))
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }
}

/// Returns `true` only when `url` is strictly inside Lumen's virtual WebView2 origins.
pub fn is_allowed_webview_url(url: &str) -> bool {
    has_origin_prefix(url, UI_ORIGIN) || has_origin_prefix(url, PREVIEW_ORIGIN)
}

fn has_origin_prefix(url: &str, origin: &str) -> bool {
    let Some(rest) = url.strip_prefix(origin) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

/// Builds the virtual origin URL used to switch `.xlsx` sheets inside the isolated preview.
pub fn sheet_switch_url(token: &str, sheet_index: usize) -> String {
    format!("{PREVIEW_ORIGIN}/doc/{token}?sheet={sheet_index}")
}

/// Computes bounded logical preview viewport height (`240..=560` px) preserving aspect ratio.
pub fn compute_image_viewport_height(width: u32, height: u32) -> i32 {
    if width == 0 || height == 0 {
        return 360;
    }
    let scaled = ((f64::from(height) / f64::from(width)) * 520.0).round() as i32;
    scaled.clamp(240, 560)
}

/// Returns `true` when Win32 file attributes indicate a cloud-only placeholder that could hydrate on read.
pub fn is_windows_placeholder_attrs(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_OFFLINE)
        != 0
}

/// Returns `true` when a reparse tag belongs to Windows Cloud Filter / OneDrive.
pub fn is_cloud_filter_reparse_tag(tag: u32) -> bool {
    (tag & IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD || tag == IO_REPARSE_TAG_ONEDRIVE
}

/// Returns `true` when `attrs` has `FILE_ATTRIBUTE_REPARSE_POINT` for a non-cloud reparse tag (junction/symlink/etc.).
pub fn is_disallowed_reparse(attrs: u32, tag: u32) -> bool {
    (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 && !is_cloud_filter_reparse_tag(tag)
}

/// Infers a friendly cloud storage provider name from `path`.
pub fn infer_cloud_provider(path: &Path) -> String {
    for component in path.components() {
        let part = component.as_os_str().to_string_lossy();
        let lower = part.to_ascii_lowercase();
        if lower == "onedrive" || lower.starts_with("onedrive - ") || lower.starts_with("onedrive-")
        {
            return "OneDrive".to_string();
        }
        if lower == "icloud drive"
            || lower == "iclouddrive"
            || lower == "mobile documents"
            || lower == "com~apple~clouddocs"
        {
            return "iCloud Drive".to_string();
        }
        if lower == "dropbox" {
            return "Dropbox".to_string();
        }
        if lower == "google drive" || lower == "googledrive" || lower == "my drive" {
            return "Google Drive".to_string();
        }
        if lower == "box" || lower == "box sync" {
            return "Box".to_string();
        }
    }
    "Cloud Storage".to_string()
}

/// Evaluates zero-hydration preview eligibility from file attributes, reparse tag, and file kind.
pub fn classify_preview_eligibility(
    path: &Path,
    attrs: u32,
    reparse_tag: Option<u32>,
    is_symlink: bool,
    is_dir: bool,
) -> PreviewEligibility {
    if is_windows_placeholder_attrs(attrs) {
        return PreviewEligibility::Placeholder {
            provider: infer_cloud_provider(path),
        };
    }
    if is_symlink {
        return PreviewEligibility::Rejected("Symlink targets are not previewed".to_string());
    }
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        match reparse_tag {
            Some(tag) if is_cloud_filter_reparse_tag(tag) => {}
            _ => {
                return PreviewEligibility::Rejected(
                    "Reparse point or junction is not a resident local file".to_string(),
                );
            }
        }
    }
    if is_dir || (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return PreviewEligibility::Rejected("Directories cannot be previewed".to_string());
    }
    PreviewEligibility::Resident
}

/// Returns `true` when `path` is a cloud placeholder or disallowed symlink/reparse point.
pub(crate) fn is_path_cloud_placeholder_or_disallowed(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        if (meta.st_flags() & DARWIN_SF_DATALESS) != 0 {
            return true;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let attrs = meta.file_attributes();
        if is_windows_placeholder_attrs(attrs) {
            return true;
        }
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            let Some((tag_attrs, tag)) = query_windows_attribute_tag(path) else {
                return true;
            };
            if is_windows_placeholder_attrs(tag_attrs) || is_disallowed_reparse(tag_attrs, tag) {
                return true;
            }
        }
    }
    false
}

/// Verifies `path` is an existing resident local directory (non-symlink, non-placeholder).
pub fn is_verified_local_directory(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    !is_path_cloud_placeholder_or_disallowed(path)
}

/// Drives chunked placeholder hydration with pre/post cancellation checks, progress reporting,
/// and post-completion residency verification.
pub fn hydrate_with_driver<D, V, F>(
    total_bytes: u64,
    chunk_size: u64,
    is_placeholder: bool,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: F,
    mut hydrate_chunk: D,
    mut verify_resident: V,
) -> HydrationEvent
where
    D: FnMut(u64, u64) -> Result<(), String>,
    V: FnMut() -> Result<bool, String>,
    F: Fn(Option<u8>),
{
    if !is_placeholder {
        return HydrationEvent::Completed;
    }
    if cancel.load(Ordering::Relaxed) {
        return HydrationEvent::Cancelled;
    }

    on_progress(Some(0));
    if total_bytes == 0 {
        if let Err(err) = hydrate_chunk(0, 0) {
            return HydrationEvent::Failed(err);
        }
        if cancel.load(Ordering::Relaxed) {
            return HydrationEvent::Cancelled;
        }
        on_progress(Some(100));
    } else {
        let step = chunk_size.max(1);
        let mut offset = 0u64;
        while offset < total_bytes {
            if cancel.load(Ordering::Relaxed) {
                return HydrationEvent::Cancelled;
            }
            let len = (total_bytes - offset).min(step);
            if let Err(err) = hydrate_chunk(offset, len) {
                return HydrationEvent::Failed(err);
            }
            if cancel.load(Ordering::Relaxed) {
                return HydrationEvent::Cancelled;
            }
            offset += len;
            let pct = ((u128::from(offset) * 100) / u128::from(total_bytes)).min(100) as u8;
            on_progress(Some(pct));
        }
    }

    match verify_resident() {
        Ok(true) => HydrationEvent::Completed,
        Ok(false) => {
            HydrationEvent::Failed("File is still marked as a cloud placeholder".to_string())
        }
        Err(err) => HydrationEvent::Failed(err),
    }
}

/// Explicitly hydrates a user-requested cloud-only placeholder file.
/// Passive preview paths (`render_preview`, `classify_preview_eligibility`,
/// `is_path_cloud_placeholder_or_disallowed`) must NEVER call this function.
pub fn hydrate_cloud_placeholder<F>(
    path: &Path,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: F,
) -> HydrationEvent
where
    F: Fn(Option<u8>),
{
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => return HydrationEvent::Failed(format!("Cannot access file: {err}")),
    };
    if meta.file_type().is_symlink() {
        return HydrationEvent::Failed("Refusing to hydrate symlink target".to_string());
    }
    if meta.is_dir() {
        return HydrationEvent::Failed("Directories cannot be hydrated".to_string());
    }
    if !meta.is_file() {
        return HydrationEvent::Failed("Target is not a regular file".to_string());
    }

    #[cfg(not(windows))]
    {
        let _ = (cancel, on_progress);
        #[cfg(target_os = "macos")]
        {
            use std::os::macos::fs::MetadataExt;
            if (meta.st_flags() & DARWIN_SF_DATALESS) != 0 {
                return HydrationEvent::Failed(
                    "Cloud placeholder hydration is only supported on Windows".to_string(),
                );
            }
        }
        HydrationEvent::Completed
    }

    #[cfg(windows)]
    {
        hydrate_cloud_placeholder_windows(path, &meta, cancel, on_progress)
    }
}

#[cfg(windows)]
fn hydrate_cloud_placeholder_windows<F>(
    path: &Path,
    meta: &fs::Metadata,
    cancel: &std::sync::atomic::AtomicBool,
    on_progress: F,
) -> HydrationEvent
where
    F: Fn(Option<u8>),
{
    use std::cell::RefCell;
    use std::io::Seek;
    use std::mem::{MaybeUninit, size_of};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{
        E_NOTIMPL, ERROR_CLOUD_FILE_NOT_SUPPORTED, ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT,
        ERROR_CLOUD_FILE_REQUEST_ABORTED, ERROR_CLOUD_FILE_REQUEST_CANCELED,
        ERROR_INVALID_FUNCTION, ERROR_NOT_A_CLOUD_FILE, ERROR_NOT_SUPPORTED, FreeLibrary, HANDLE,
        HMODULE,
    };
    use windows::Win32::Storage::CloudFilters::{CF_HYDRATE_FLAG_NONE, CF_HYDRATE_FLAGS};
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::core::{Error, HRESULT, s, w};

    type CfHydratePlaceholderFn = unsafe extern "system" fn(
        HANDLE,
        i64,
        i64,
        CF_HYDRATE_FLAGS,
        *mut core::ffi::c_void,
    ) -> HRESULT;

    struct ModuleGuard(HMODULE);
    impl Drop for ModuleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = FreeLibrary(self.0);
                }
            }
        }
    }

    fn is_unsupported_cf_hr(hr: HRESULT) -> bool {
        hr == E_NOTIMPL
            || hr == HRESULT::from_win32(ERROR_NOT_A_CLOUD_FILE.0)
            || hr == HRESULT::from_win32(ERROR_CLOUD_FILE_NOT_SUPPORTED.0)
            || hr == HRESULT::from_win32(ERROR_CLOUD_FILE_NOT_UNDER_SYNC_ROOT.0)
            || hr == HRESULT::from_win32(ERROR_NOT_SUPPORTED.0)
            || hr == HRESULT::from_win32(ERROR_INVALID_FUNCTION.0)
    }

    fn is_cancelled_cf_hr(hr: HRESULT) -> bool {
        hr == HRESULT::from_win32(ERROR_CLOUD_FILE_REQUEST_CANCELED.0)
            || hr == HRESULT::from_win32(ERROR_CLOUD_FILE_REQUEST_ABORTED.0)
    }

    fn verify_path_resident(path: &Path) -> Result<bool, String> {
        let post_meta = fs::symlink_metadata(path)
            .map_err(|err| format!("Failed to verify hydrated file attributes: {err}"))?;
        if post_meta.file_type().is_symlink() || !post_meta.is_file() {
            return Err("Target changed into non-regular file during hydration".to_string());
        }
        let attrs = post_meta.file_attributes();
        if is_windows_placeholder_attrs(attrs) {
            return Ok(false);
        }
        if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            let Some((tag_attrs, tag)) = query_windows_attribute_tag(path) else {
                return Err("Unable to inspect reparse tag after hydration".to_string());
            };
            if is_disallowed_reparse(tag_attrs, tag) {
                return Err("Target has disallowed reparse tag after hydration".to_string());
            }
            if is_windows_placeholder_attrs(tag_attrs) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    let pre_attrs = meta.file_attributes();
    let is_placeholder = if (pre_attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        let Some((tag_attrs, tag)) = query_windows_attribute_tag(path) else {
            return HydrationEvent::Failed(
                "Unable to inspect reparse point attributes before hydration".to_string(),
            );
        };
        if is_disallowed_reparse(tag_attrs, tag) {
            return HydrationEvent::Failed(
                "Refusing to hydrate non-cloud reparse point".to_string(),
            );
        }
        is_windows_placeholder_attrs(tag_attrs) || is_windows_placeholder_attrs(pre_attrs)
    } else {
        is_windows_placeholder_attrs(pre_attrs)
    };

    if !is_placeholder {
        return HydrationEvent::Completed;
    }
    if cancel.load(Ordering::Relaxed) {
        return HydrationEvent::Cancelled;
    }

    // Open WITHOUT FILE_FLAG_OPEN_NO_RECALL so explicit user-triggered hydration can recall data.
    let file = match fs::OpenOptions::new()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .open(path)
    {
        Ok(file) => file,
        Err(err) => return HydrationEvent::Failed(format!("Failed to open placeholder: {err}")),
    };

    let opened_meta = match file.metadata() {
        Ok(m) => m,
        Err(err) => {
            return HydrationEvent::Failed(format!("Failed to stat opened placeholder: {err}"));
        }
    };
    if !opened_meta.is_file() {
        return HydrationEvent::Failed("Target is not a regular file".to_string());
    }
    let mut post_info = MaybeUninit::<FILE_ATTRIBUTE_TAG_INFO>::zeroed();
    if unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileAttributeTagInfo,
            post_info.as_mut_ptr().cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    }
    .is_ok()
    {
        let info = unsafe { post_info.assume_init() };
        if is_disallowed_reparse(info.FileAttributes, info.ReparseTag) {
            return HydrationEvent::Failed(
                "Refusing to hydrate non-cloud reparse point".to_string(),
            );
        }
    }

    let file_size = opened_meta.len();
    let file_slot = RefCell::new(Some(file));

    const CF_CHUNK_BYTES: u64 = 1024 * 1024;
    const READ_CHUNK_BYTES: u64 = 256 * 1024;

    if let Ok(module) =
        unsafe { LoadLibraryExW(w!("cldapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
    {
        let _mod_guard = ModuleGuard(module);
        if let Some(proc_addr) = unsafe { GetProcAddress(module, s!("CfHydratePlaceholder")) } {
            let cf_hydrate: CfHydratePlaceholderFn = unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, CfHydratePlaceholderFn>(
                    proc_addr,
                )
            };
            let unsupported_first_chunk = std::cell::Cell::new(false);
            let cf_cancelled = std::cell::Cell::new(false);
            let event = hydrate_with_driver(
                file_size,
                CF_CHUNK_BYTES,
                true,
                cancel,
                &on_progress,
                |offset, len| {
                    let guard = file_slot.borrow();
                    let Some(f) = guard.as_ref() else {
                        return Err("Placeholder file handle closed unexpectedly".to_string());
                    };
                    let off_i64 = i64::try_from(offset)
                        .map_err(|_| "Placeholder offset exceeds i64 range".to_string())?;
                    let len_i64 = i64::try_from(len)
                        .map_err(|_| "Placeholder chunk length exceeds i64 range".to_string())?;
                    let hr = unsafe {
                        cf_hydrate(
                            HANDLE(f.as_raw_handle()),
                            off_i64,
                            len_i64,
                            CF_HYDRATE_FLAG_NONE,
                            core::ptr::null_mut(),
                        )
                    };
                    if hr.is_ok() {
                        return Ok(());
                    }
                    if is_cancelled_cf_hr(hr) && cancel.load(Ordering::Relaxed) {
                        cf_cancelled.set(true);
                        return Err("Hydration cancelled".to_string());
                    }
                    if offset == 0 && is_unsupported_cf_hr(hr) {
                        unsupported_first_chunk.set(true);
                        return Err("Unsupported by CfHydratePlaceholder".to_string());
                    }
                    Err(format!(
                        "Cloud hydration failed: {}",
                        Error::from_hresult(hr)
                    ))
                },
                || {
                    drop(file_slot.borrow_mut().take());
                    verify_path_resident(path)
                },
            );

            if cf_cancelled.get() {
                return HydrationEvent::Cancelled;
            }
            if !unsupported_first_chunk.get() {
                return event;
            }
        }
    }

    // Fallback to chunked std::io::Read when provider does not use Windows Cloud Filter.
    if let Some(ref mut f) = *file_slot.borrow_mut()
        && let Err(err) = f.rewind()
    {
        return HydrationEvent::Failed(format!("Failed to rewind placeholder stream: {err}"));
    }

    let mut buf = vec![0u8; READ_CHUNK_BYTES as usize];
    hydrate_with_driver(
        file_size,
        READ_CHUNK_BYTES,
        true,
        cancel,
        &on_progress,
        |_, len| {
            let mut guard = file_slot.borrow_mut();
            let Some(f) = guard.as_mut() else {
                return Err("Placeholder file handle closed unexpectedly".to_string());
            };
            let mut remaining = len as usize;
            while remaining > 0 {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let to_read = remaining.min(buf.len());
                match f.read(&mut buf[..to_read]) {
                    Ok(0) => break,
                    Ok(n) => remaining -= n,
                    Err(err) => {
                        return Err(format!("Failed reading placeholder bytes: {err}"));
                    }
                }
            }
            Ok(())
        },
        || {
            drop(file_slot.borrow_mut().take());
            verify_path_resident(path)
        },
    )
}

/// Renders an isolated CSP-protected HTML card for cloud-only placeholder files.
pub fn render_placeholder_html(name: &str, path: &str, provider: &str, nonce: &str) -> String {
    let csp = build_csp_meta(nonce);
    let css = base_document_css();
    let esc_name = escape_html(name);
    let esc_path = escape_html(path);
    let esc_provider = escape_html(provider);
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
{csp}
<style nonce="{nonce}">
{css}
.lumen-placeholder-wrap {{
  min-height: 100vh;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
}}
.lumen-placeholder-card {{
  max-width: 480px;
  width: 100%;
  padding: 22px 24px;
  border-radius: 12px;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
}}
.lumen-placeholder-pill {{
  display: inline-flex;
  align-items: center;
  padding: 3px 10px;
  border-radius: 999px;
  background: var(--badge-bg);
  border: 1px solid var(--badge-border);
  color: var(--badge-text);
  font-size: 11.5px;
  font-weight: 600;
  margin-bottom: 10px;
}}
.lumen-placeholder-title {{
  margin: 0 0 6px;
  font-size: 16px;
  font-weight: 650;
  color: var(--text);
  word-break: break-word;
}}
.lumen-placeholder-desc {{
  margin: 0 0 12px;
  font-size: 13px;
  color: var(--text-secondary);
}}
.lumen-placeholder-path {{
  padding: 8px 10px;
  border-radius: 7px;
  background: var(--surface-code);
  border: 1px solid var(--border-soft);
  font-family: "SF Mono", Consolas, Menlo, monospace;
  font-size: 11.5px;
  color: var(--text-secondary);
  word-break: break-all;
}}
</style>
</head>
<body class="lumen-mode-placeholder">
<main class="lumen-doc-body">
  <div class="lumen-placeholder-wrap">
    <section class="lumen-placeholder-card">
      <div class="lumen-placeholder-pill">{esc_provider} · 仅云端占位 · 零下载</div>
      <h1 class="lumen-placeholder-title">{esc_name}</h1>
      <p class="lumen-placeholder-desc">此文件当前仅保存在云端，未下载到本地。为避免自动触发流量下载，Lumen 不会读取其内容；按 Enter 可在默认应用中打开并按需同步。</p>
      <div class="lumen-placeholder-path">{esc_path}</div>
    </section>
  </div>
</main>
</body>
</html>"#
    )
}

/// Renders a preview package using synthetic Windows attributes before reading `path`.
pub fn render_preview_with_synthetic_attrs(
    path: &Path,
    attrs: u32,
    reparse_tag: Option<u32>,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
) -> PreviewOutcome {
    let name = file_display_name(path);
    let path_str = path.display().to_string();
    let is_symlink = fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    match classify_preview_eligibility(
        path,
        attrs,
        reparse_tag,
        is_symlink,
        (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0,
    ) {
        PreviewEligibility::Placeholder { provider } => PreviewOutcome::Placeholder {
            name,
            path: path_str,
            provider,
        },
        PreviewEligibility::Rejected(reason) => PreviewOutcome::Unavailable {
            path: path_str,
            reason,
        },
        PreviewEligibility::Resident => render_preview(path, query, registry, sheet_index),
    }
}

/// Returns `Some(reason)` when `path` has a file extension or type that Lumen preview does not
/// support (e.g. `.mp4`, `.zip`, `.iso`), checked passively without opening or hydrating the file.
pub fn unsupported_preview_reason(path: &Path) -> Option<String> {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext.is_empty() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if is_supported_extensionless_text_name(&name) {
            return None;
        }
        return Some("Preview is not supported for this file type".to_string());
    }
    if is_supported_preview_extension(&ext) {
        return None;
    }
    Some(format!("Preview is not supported for .{ext} files"))
}

fn is_supported_extensionless_text_name(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "readme"
            | "license"
            | "licence"
            | "changelog"
            | "authors"
            | "contributors"
            | "notice"
            | "makefile"
            | "dockerfile"
            | "procfile"
            | "rakefile"
            | "gemfile"
            | "vagrantfile"
            | "justfile"
            | ".gitignore"
            | ".gitattributes"
            | ".gitmodules"
            | ".editorconfig"
            | ".dockerignore"
            | ".env"
    )
}

fn is_supported_preview_extension(ext: &str) -> bool {
    matches!(
        ext,
        "md" | "markdown"
            | "mdx"
            | "html"
            | "htm"
            | "docx"
            | "xlsx"
            | "csv"
            | "tsv"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "ico"
            | "txt"
            | "text"
            | "rst"
            | "tex"
            | "bib"
            | "org"
            | "adoc"
            | "asciidoc"
            | "srt"
            | "vtt"
            | "svg"
            | "env"
            | "gitignore"
            | "gitattributes"
            | "dockerignore"
            | "editorconfig"
            | "lock"
            | "jsonl"
            | "ndjson"
            | "properties"
            | "kdl"
            | "ron"
            | "nix"
            | "tf"
            | "tfvars"
            | "hcl"
            | "scala"
            | "clj"
            | "cljs"
            | "groovy"
            | "pl"
            | "pm"
            | "jl"
            | "nim"
            | "asm"
            | "s"
            | "diff"
            | "patch"
    ) || is_code_extension(ext)
}

/// Renders a non-hydrating preview package for `path`.
pub fn render_preview(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
) -> PreviewOutcome {
    render_preview_with_engine(path, query, registry, sheet_index, None)
}

/// Renders a non-hydrating preview package for `path`, reusing `engine` for indexed PDF excerpts
/// when available so preview never spawns a `lumen-names` background thread.
pub fn render_preview_with_engine(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    let path_str = path.display().to_string();
    let title = file_display_name(path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let format = PreviewFormat::from_extension(&ext);
    match format {
        PreviewFormat::Pdf => render_pdf_preview(path, &title, &path_str, query, registry, engine),
        PreviewFormat::Image => render_image_preview(path, &title, &path_str, &ext, registry),
        PreviewFormat::Docx => render_docx_preview(path, &title, &path_str, query, registry),
        PreviewFormat::Xlsx => {
            render_xlsx_preview(path, &title, &path_str, query, registry, sheet_index)
        }
        PreviewFormat::Delimited => {
            let delimiter = if ext == "tsv" { '\t' } else { ',' };
            render_delimited_preview(path, &title, &path_str, &ext, delimiter, query, registry)
        }
        PreviewFormat::Markdown => {
            render_markdown_preview(path, &title, &path_str, query, registry)
        }
        PreviewFormat::Html => render_html_preview(path, &title, &path_str, query, registry),
        PreviewFormat::CodeOrText { is_code } => {
            render_text_preview(path, &title, &path_str, &ext, is_code, query, registry)
        }
    }
}

/// Decodes an `.xlsx` workbook buffer via `lumen`'s C FFI (`lumen_preview_xlsx_json`).
pub fn preview_xlsx_via_ffi(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    // Keep a Rust reference to `lumen` so every binary/test target links its FFI symbols.
    let _ = lumen::MAX_DOCUMENT;
    let ptr = unsafe { lumen_preview_xlsx_json(bytes.as_ptr(), bytes.len()) };
    if ptr.is_null() {
        return None;
    }
    let json = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned);
    unsafe { lumen_string_free(ptr) };
    json
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewFormat {
    Markdown,
    Html,
    Docx,
    Xlsx,
    Delimited,
    Pdf,
    Image,
    CodeOrText { is_code: bool },
}

impl PreviewFormat {
    fn from_extension(ext: &str) -> Self {
        match ext {
            "md" | "markdown" | "mdx" => Self::Markdown,
            "html" | "htm" => Self::Html,
            "docx" => Self::Docx,
            "xlsx" => Self::Xlsx,
            "csv" | "tsv" => Self::Delimited,
            "pdf" => Self::Pdf,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" => Self::Image,
            _ if is_code_extension(ext) => Self::CodeOrText { is_code: true },
            _ => Self::CodeOrText { is_code: false },
        }
    }
}

fn is_code_extension(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "swift"
            | "py"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "mjs"
            | "cjs"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "cs"
            | "rb"
            | "php"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "bat"
            | "cmd"
            | "sql"
            | "css"
            | "scss"
            | "less"
            | "vue"
            | "svelte"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "yaml"
            | "yml"
            | "json"
            | "jsonc"
            | "xml"
            | "plist"
            | "gradle"
            | "cmake"
            | "r"
            | "lua"
            | "dart"
            | "zig"
            | "ex"
            | "exs"
            | "elm"
            | "hs"
            | "ml"
            | "proto"
            | "graphql"
            | "log"
    )
}

enum ResidentRead {
    Bytes(Vec<u8>),
    Header { bytes: Vec<u8>, total_len: u64 },
    Placeholder { name: String, provider: String },
    Unavailable(String),
}

fn read_resident_bounded(path: &Path, max_bytes: usize) -> ResidentRead {
    read_resident_impl(path, max_bytes, false)
}

fn verify_resident_header_only(path: &Path, header_bytes: usize) -> ResidentRead {
    read_resident_impl(path, header_bytes, true)
}

#[cfg(target_os = "macos")]
struct NoMaterialization(i32);

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
    fn getiopolicy_np(kind: i32, scope: i32) -> i32;
}

#[cfg(target_os = "macos")]
impl NoMaterialization {
    fn enter() -> std::io::Result<Self> {
        let old = unsafe { getiopolicy_np(3, 1) };
        if old < 0 || unsafe { setiopolicy_np(3, 1, 1) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self(old))
    }
}

#[cfg(target_os = "macos")]
impl Drop for NoMaterialization {
    fn drop(&mut self) {
        let _ = unsafe { setiopolicy_np(3, 1, self.0) };
    }
}

#[cfg(unix)]
fn read_resident_impl(path: &Path, max_bytes: usize, header_only: bool) -> ResidentRead {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let name = file_display_name(path);
    let preflight = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => return ResidentRead::Unavailable(format!("Cannot access file: {err}")),
    };
    if preflight.file_type().is_symlink() {
        return ResidentRead::Unavailable("Symlink targets are not previewed".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as MacMetadataExt;
        if (preflight.st_flags() & DARWIN_SF_DATALESS) != 0 {
            return ResidentRead::Placeholder {
                name,
                provider: infer_cloud_provider(path),
            };
        }
    }
    if !preflight.is_file() {
        return ResidentRead::Unavailable("Target is not a regular file".to_string());
    }
    if !header_only && preflight.len() > max_bytes as u64 {
        return ResidentRead::Unavailable(format!(
            "File exceeds {} MiB preview limit",
            max_bytes / (1024 * 1024)
        ));
    }

    #[cfg(target_os = "macos")]
    let _no_mat = match NoMaterialization::enter() {
        Ok(guard) => guard,
        Err(err) => {
            return ResidentRead::Unavailable(format!("Could not disable cloud recall: {err}"));
        }
    };

    #[cfg(target_os = "macos")]
    const OPEN_FLAGS: i32 = 0x2000_0000 | 0x0000_0004; // O_NOFOLLOW_ANY | O_NONBLOCK
    #[cfg(not(target_os = "macos"))]
    const OPEN_FLAGS: i32 = 0o400_000 | 0o4_000; // O_NOFOLLOW | O_NONBLOCK

    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(OPEN_FLAGS)
        .open(path)
    {
        Ok(file) => file,
        Err(err) => return ResidentRead::Unavailable(format!("Failed to open file: {err}")),
    };

    let opened = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => return ResidentRead::Unavailable(format!("Failed to stat file: {err}")),
    };

    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as MacMetadataExt;
        if (opened.st_flags() & DARWIN_SF_DATALESS) != 0 {
            return ResidentRead::Placeholder {
                name,
                provider: infer_cloud_provider(path),
            };
        }
    }

    if !opened.is_file()
        || opened.dev() != preflight.dev()
        || opened.ino() != preflight.ino()
        || (!header_only && (opened.len() > max_bytes as u64 || opened.len() != preflight.len()))
    {
        return ResidentRead::Unavailable("File changed or exceeded preview limit".to_string());
    }

    if header_only {
        let mut buf = Vec::with_capacity(max_bytes);
        if let Err(err) = file.take(max_bytes as u64).read_to_end(&mut buf) {
            return ResidentRead::Unavailable(format!("Failed to read header: {err}"));
        }
        return ResidentRead::Header {
            bytes: buf,
            total_len: opened.len(),
        };
    }

    let mut buf = Vec::with_capacity((opened.len() as usize).min(max_bytes));
    if let Err(err) = file.take(max_bytes as u64 + 1).read_to_end(&mut buf) {
        return ResidentRead::Unavailable(format!("Failed to read file: {err}"));
    }
    if buf.len() > max_bytes {
        return ResidentRead::Unavailable(format!(
            "File exceeds {} MiB preview limit",
            max_bytes / (1024 * 1024)
        ));
    }
    ResidentRead::Bytes(buf)
}

#[cfg(windows)]
fn query_windows_attribute_tag(path: &Path) -> Option<(u32, u32)> {
    use std::mem::{MaybeUninit, size_of};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FileAttributeTagInfo, GetFileInformationByHandleEx,
    };

    let file = fs::OpenOptions::new()
        .access_mode(0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags(
            (FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
                .0,
        )
        .open(path)
        .ok()?;

    let mut info = MaybeUninit::<FILE_ATTRIBUTE_TAG_INFO>::zeroed();
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileAttributeTagInfo,
            info.as_mut_ptr().cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    }
    .ok()?;
    let info = unsafe { info.assume_init() };
    Some((info.FileAttributes, info.ReparseTag))
}

#[cfg(windows)]
fn read_resident_impl(path: &Path, max_bytes: usize, header_only: bool) -> ResidentRead {
    use std::mem::{MaybeUninit, size_of};
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_TAG_INFO, FILE_FLAG_OPEN_NO_RECALL, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    };

    let name = file_display_name(path);
    let preflight = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => return ResidentRead::Unavailable(format!("Cannot access file: {err}")),
    };
    let pre_attrs = preflight.file_attributes();
    let pre_symlink = preflight.file_type().is_symlink();
    if is_windows_placeholder_attrs(pre_attrs) {
        return ResidentRead::Placeholder {
            name,
            provider: infer_cloud_provider(path),
        };
    }

    let (tag_attrs, reparse_tag) = match query_windows_attribute_tag(path) {
        Some((attrs, tag)) => (attrs, Some(tag)),
        None => (pre_attrs, None),
    };
    match classify_preview_eligibility(
        path,
        tag_attrs,
        reparse_tag,
        pre_symlink,
        preflight.is_dir(),
    ) {
        PreviewEligibility::Placeholder { provider } => {
            return ResidentRead::Placeholder { name, provider };
        }
        PreviewEligibility::Rejected(reason) => return ResidentRead::Unavailable(reason),
        PreviewEligibility::Resident => {}
    }

    if !preflight.is_file() {
        return ResidentRead::Unavailable("Target is not a regular file".to_string());
    }
    if !header_only && preflight.len() > max_bytes as u64 {
        return ResidentRead::Unavailable(format!(
            "File exceeds {} MiB preview limit",
            max_bytes / (1024 * 1024)
        ));
    }

    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_NO_RECALL.0)
        .open(path)
    {
        Ok(file) => file,
        Err(err) => return ResidentRead::Unavailable(format!("Failed to open file: {err}")),
    };

    let opened = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => return ResidentRead::Unavailable(format!("Failed to stat file: {err}")),
    };
    let mut post_info = MaybeUninit::<FILE_ATTRIBUTE_TAG_INFO>::zeroed();
    let post_ok = unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileAttributeTagInfo,
            post_info.as_mut_ptr().cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    }
    .is_ok();
    let (post_attrs, post_tag) = if post_ok {
        let info = unsafe { post_info.assume_init() };
        (info.FileAttributes, Some(info.ReparseTag))
    } else {
        (opened.file_attributes(), None)
    };
    match classify_preview_eligibility(path, post_attrs, post_tag, false, opened.is_dir()) {
        PreviewEligibility::Placeholder { provider } => {
            return ResidentRead::Placeholder { name, provider };
        }
        PreviewEligibility::Rejected(reason) => return ResidentRead::Unavailable(reason),
        PreviewEligibility::Resident => {}
    }

    if !opened.is_file()
        || (!header_only && (opened.len() > max_bytes as u64 || opened.len() != preflight.len()))
    {
        return ResidentRead::Unavailable("File changed or exceeded preview limit".to_string());
    }

    if header_only {
        let mut buf = Vec::with_capacity(max_bytes);
        if let Err(err) = file.take(max_bytes as u64).read_to_end(&mut buf) {
            return ResidentRead::Unavailable(format!("Failed to read header: {err}"));
        }
        return ResidentRead::Header {
            bytes: buf,
            total_len: opened.len(),
        };
    }

    let mut buf = Vec::with_capacity((opened.len() as usize).min(max_bytes));
    if let Err(err) = file.take(max_bytes as u64 + 1).read_to_end(&mut buf) {
        return ResidentRead::Unavailable(format!("Failed to read file: {err}"));
    }
    if buf.len() > max_bytes {
        return ResidentRead::Unavailable(format!(
            "File exceeds {} MiB preview limit",
            max_bytes / (1024 * 1024)
        ));
    }
    ResidentRead::Bytes(buf)
}

#[cfg(not(any(unix, windows)))]
fn read_resident_impl(path: &Path, max_bytes: usize, header_only: bool) -> ResidentRead {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return ResidentRead::Unavailable("Cannot access file".to_string());
    };
    if !meta.is_file() || (!header_only && meta.len() > max_bytes as u64) {
        return ResidentRead::Unavailable("Unsupported or oversized file".to_string());
    }
    match fs::read(path) {
        Ok(bytes) if header_only => ResidentRead::Header {
            total_len: bytes.len() as u64,
            bytes: bytes.into_iter().take(max_bytes).collect(),
        },
        Ok(bytes) => ResidentRead::Bytes(bytes),
        Err(err) => ResidentRead::Unavailable(err.to_string()),
    }
}

fn read_bytes_or_outcome(
    path: &Path,
    path_str: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, Box<PreviewOutcome>> {
    match read_resident_bounded(path, max_bytes) {
        ResidentRead::Bytes(bytes) => Ok(bytes),
        ResidentRead::Header { bytes, .. } => Ok(bytes),
        ResidentRead::Placeholder { name, provider } => {
            Err(Box::new(PreviewOutcome::Placeholder {
                name,
                path: path_str.to_string(),
                provider,
            }))
        }
        ResidentRead::Unavailable(reason) => Err(Box::new(PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason,
        })),
    }
}

// MARK: - Format Renderers

fn render_text_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    is_code: bool,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Binary or non-UTF-8 file cannot be previewed as text".to_string(),
        };
    };

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;

    let badge = if ext.is_empty() {
        "TEXT".to_string()
    } else {
        ext.to_ascii_uppercase()
    };
    let header_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {} lines</span></div>",
        escape_html(title),
        escape_html(&badge),
        lines.len()
    );

    let body_html = if is_code {
        let mut out = String::with_capacity(normalized.len() + lines.len() * 44);
        out.push_str(&header_html);
        out.push_str("<pre class=\"lumen-code-view\"><code>");
        for line in &lines {
            out.push_str("<span class=\"lumen-code-line\">");
            out.push_str(&highlight_text_to_html(
                line,
                &needles,
                &mut match_count,
                &mut active_set,
            ));
            out.push('\n');
            out.push_str("</span>");
        }
        out.push_str("</code></pre>");
        out
    } else {
        let highlighted =
            highlight_text_to_html(&normalized, &needles, &mut match_count, &mut active_set);
        format!("{header_html}<div class=\"lumen-plain-prose\">{highlighted}</div>")
    };

    let format_label = if ext.is_empty() {
        if is_code { "code" } else { "txt" }
    } else {
        ext
    };
    wrap_and_register(
        path_str,
        title,
        format_label,
        &body_html,
        if is_code {
            "lumen-mode-code"
        } else {
            "lumen-mode-plain"
        },
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        460,
        registry,
    )
}

fn render_markdown_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Markdown file is not valid UTF-8".to_string(),
        };
    };

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut ctx = MarkdownContext::new(base_dir, registry);
    let rendered = ctx.render_document(&text);
    let body_html = format!("<article class=\"lumen-markdown\">{rendered}</article>");
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&body_html, &needles);

    wrap_and_register(
        path_str,
        title,
        "md",
        &body_html,
        "lumen-mode-markdown",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        460,
        registry,
    )
}

fn render_html_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_html) = decode_html_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Empty or undecodable HTML document".to_string(),
        };
    };

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut resolver = LocalSiblingImageResolver::new(base_dir, registry);
    let sanitized = HTMLSanitizer::sanitize(&raw_html, &mut |raw_src| resolver.resolve(raw_src));
    let body_html = format!("<div class=\"lumen-html-doc\">{sanitized}</div>");
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&body_html, &needles);

    wrap_and_register(
        path_str,
        title,
        "html",
        &body_html,
        "lumen-mode-html",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        460,
        registry,
    )
}

fn render_delimited_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    delimiter: char,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Delimited file is not valid UTF-8".to_string(),
        };
    };
    let (rows, truncated) =
        parse_delimited(&text, delimiter, MAX_DELIMITED_ROWS, MAX_DELIMITED_COLS);
    if rows.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Delimited file has no rows".to_string(),
        };
    }

    let col_count = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut html = String::from(
        "<div class=\"lumen-sheet-shell\"><div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>",
    );
    let header_row = &rows[0];
    for c in 0..col_count {
        let label = header_row
            .get(c)
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| excel_column_name(c));
        html.push_str("<th>");
        html.push_str(&escape_html(&label));
        html.push_str("</th>");
    }
    html.push_str("</tr></thead><tbody>");
    for (idx, row) in rows.iter().skip(1).enumerate() {
        html.push_str("<tr><td class=\"lumen-row-num\">");
        html.push_str(&(idx + 1).to_string());
        html.push_str("</td>");
        for c in 0..col_count {
            let cell = row.get(c).map(String::as_str).unwrap_or("");
            if is_numeric_cell(cell) {
                html.push_str("<td class=\"lumen-num\">");
            } else {
                html.push_str("<td>");
            }
            html.push_str(&escape_html(cell));
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str("</tbody></table></div>");
    if truncated {
        html.push_str(&format!(
            "<div class=\"lumen-truncated-note\">Preview truncated at {MAX_DELIMITED_ROWS} rows / {MAX_DELIMITED_COLS} columns.</div>"
        ));
    }
    html.push_str("</div>");

    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&html, &needles);

    wrap_and_register(
        path_str,
        title,
        ext,
        &html,
        "lumen-mode-spreadsheet",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        480,
        registry,
    )
}

#[derive(Deserialize)]
struct XlsxPayloadJson {
    sheets: Vec<XlsxSheetJson>,
}

#[derive(Deserialize)]
struct XlsxSheetJson {
    name: String,
    rows: Vec<Vec<String>>,
    truncated: bool,
}

fn render_xlsx_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_json) = preview_xlsx_via_ffi(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Could not decode .xlsx workbook".to_string(),
        };
    };
    let Ok(decoded) = serde_json::from_str::<XlsxPayloadJson>(&raw_json) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Invalid .xlsx preview payload".to_string(),
        };
    };
    if decoded.sheets.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Workbook contains no worksheets".to_string(),
        };
    }

    let active_sheet = sheet_index.min(decoded.sheets.len() - 1);
    let sheet_names: Vec<String> = decoded.sheets.iter().map(|s| s.name.clone()).collect();

    let mut html = String::with_capacity(4096);
    html.push_str("<div class=\"lumen-sheet-shell\">");
    html.push_str("<div class=\"lumen-sheet-tabs\" role=\"tablist\">");
    for (idx, sheet) in decoded.sheets.iter().enumerate() {
        let active = if idx == active_sheet {
            " is-active"
        } else {
            ""
        };
        let selected = if idx == active_sheet { "true" } else { "false" };
        html.push_str(&format!(
            "<button type=\"button\" class=\"lumen-sheet-tab{active}\" role=\"tab\" aria-selected=\"{selected}\" data-sheet-idx=\"{idx}\" data-sheet-name=\"{}\">{}</button>",
            escape_html(&sheet.name),
            escape_html(&sheet.name)
        ));
    }
    html.push_str("</div>");

    for (idx, sheet) in decoded.sheets.iter().enumerate() {
        let active = if idx == active_sheet {
            " is-active"
        } else {
            ""
        };
        html.push_str(&format!(
            "<section class=\"lumen-sheet-panel{active}\" data-sheet-idx=\"{idx}\" data-sheet-name=\"{}\">",
            escape_html(&sheet.name)
        ));
        if sheet.rows.is_empty() {
            html.push_str("<div class=\"lumen-sheet-empty\">Empty sheet</div>");
        } else {
            let col_count = sheet.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            html.push_str("<div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table\"><thead><tr><th class=\"lumen-row-num\">#</th>");
            for c in 0..col_count {
                html.push_str("<th>");
                html.push_str(&excel_column_name(c));
                html.push_str("</th>");
            }
            html.push_str("</tr></thead><tbody>");
            for (r_idx, row) in sheet.rows.iter().enumerate() {
                if r_idx == 0 {
                    html.push_str(
                        "<tr class=\"lumen-first-row\"><td class=\"lumen-row-num\">1</td>",
                    );
                } else {
                    html.push_str(&format!(
                        "<tr><td class=\"lumen-row-num\">{}</td>",
                        r_idx + 1
                    ));
                }
                for c in 0..col_count {
                    let cell = row.get(c).map(String::as_str).unwrap_or("");
                    if is_numeric_cell(cell) {
                        html.push_str("<td class=\"lumen-num\">");
                    } else {
                        html.push_str("<td>");
                    }
                    html.push_str(&escape_html(cell));
                    html.push_str("</td>");
                }
                html.push_str("</tr>");
            }
            html.push_str("</tbody></table></div>");
        }
        if sheet.truncated {
            html.push_str("<div class=\"lumen-truncated-note\">Large workbook preview truncated to keep rendering instant.</div>");
        }
        html.push_str("</section>");
    }
    html.push_str("</div>");

    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&html, &needles);

    wrap_and_register(
        path_str,
        title,
        "xlsx",
        &html,
        "lumen-mode-spreadsheet",
        "",
        query,
        Some(match_count),
        sheet_names,
        active_sheet,
        500,
        registry,
    )
}

fn render_docx_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let body_inner = match extract_docx_html(&bytes, registry) {
        Ok(html) if !html.trim().is_empty() => html,
        Ok(_) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: "DOCX document has no visible content".to_string(),
            };
        }
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: format!("Could not decode .docx archive: {err}"),
            };
        }
    };

    let wrapped_body = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">{body_inner}</div></div>"
    );
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&wrapped_body, &needles);

    wrap_and_register(
        path_str,
        title,
        "docx",
        &wrapped_body,
        "lumen-mode-word",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        500,
        registry,
    )
}

fn render_pdf_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    let (header, total_len) = match verify_resident_header_only(path, 32) {
        ResidentRead::Header { bytes, total_len } => (bytes, total_len),
        ResidentRead::Bytes(bytes) => {
            let len = bytes.len() as u64;
            (bytes, len)
        }
        ResidentRead::Placeholder { name, provider } => {
            return PreviewOutcome::Placeholder {
                name,
                path: path_str.to_string(),
                provider,
            };
        }
        ResidentRead::Unavailable(reason) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason,
            };
        }
    };

    let pdf_version = parse_pdf_version(&header);
    let excerpt = match engine {
        Some(eng) => eng.excerpt(path_str, query, None, 1800),
        None => lookup_pdf_excerpt(path_str, query),
    };
    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;

    let size_label = format_byte_size(total_len);
    let version_badge = pdf_version
        .as_deref()
        .map(|v| format!("PDF {v}"))
        .unwrap_or_else(|| "PDF".to_string());

    let excerpt_html = if let Some(text) = excerpt.as_deref() {
        let highlighted = highlight_text_to_html(text, &needles, &mut match_count, &mut active_set);
        format!("<div class=\"lumen-pdf-excerpt\">{highlighted}</div>")
    } else {
        "<div class=\"lumen-pdf-empty\">此 PDF 尚未提取正文摘要或不包含可索引文本层。可按 Enter 使用系统默认 PDF 阅读器查看完整页面。</div>".to_string()
    };

    let body_html = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">\
        <div class=\"lumen-pdf-header\"><span class=\"lumen-remote-badge\">{version_badge}</span>\
        <span class=\"lumen-file-meta\">{size_label}</span></div>\
        <h2 class=\"lumen-pdf-title\">{}</h2>\
        {excerpt_html}\
        </div></div>",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "pdf",
        &body_html,
        "lumen-mode-word",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        460,
        registry,
    )
}

fn parse_pdf_version(header: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(header.get(..header.len().min(16))?).ok()?;
    let rest = text.strip_prefix("%PDF-")?;
    let ver: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (!ver.is_empty()).then_some(ver)
}

fn lookup_pdf_excerpt(path_str: &str, query: Option<&str>) -> Option<String> {
    let db_path = lumen::standard_database();
    if !db_path.is_file() {
        return None;
    }
    let session = lumen::SearchSession::open_with_names(&db_path, false).ok()?;
    session.excerpt(path_str, query, None, 1800).ok().flatten()
}

fn render_image_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_IMAGE_BYTES) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(mime) = sniff_raster_image_mime(&bytes, Some(ext)) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Unsupported or corrupted image file".to_string(),
        };
    };
    let Some((width, height)) = parse_image_dimensions(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: "Could not decode image dimensions".to_string(),
        };
    };

    let data_uri = format!("data:{mime};base64,{}", crate::apps::base64_encode(&bytes));
    let viewport_height = compute_image_viewport_height(width, height);

    let body_html = format!(
        "<div class=\"lumen-image-stage\">\
        <img class=\"lumen-image-fit\" src=\"{}\" alt=\"{}\">\
        <div class=\"lumen-image-meta\">{} × {} px</div>\
        </div>",
        escape_html(&data_uri),
        escape_html(title),
        width,
        height
    );

    wrap_and_register(
        path_str,
        title,
        ext,
        &body_html,
        "lumen-mode-image",
        "",
        None,
        Some(0),
        Vec::new(),
        0,
        viewport_height,
        registry,
    )
}

// MARK: - Image Header Parser

fn sniff_raster_image_mime(bytes: &[u8], ext: Option<&str>) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        return Some("image/bmp");
    }
    if bytes.len() >= 22
        && bytes[0..2] == [0, 0]
        && (bytes[2..4] == [1, 0] || bytes[2..4] == [2, 0])
    {
        return Some("image/x-icon");
    }
    let _ = ext;
    None
}

/// Decodes real `(width, height)` pixels from PNG, JPEG (SOF0..SOF15 + EXIF orientation), GIF, BMP, WebP, or ICO headers.
pub fn parse_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG IHDR
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (w > 0 && h > 0).then_some((w, h));
    }

    // GIF87a / GIF89a
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u32::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?));
        let h = u32::from(u16::from_le_bytes(bytes[8..10].try_into().ok()?));
        return (w > 0 && h > 0).then_some((w, h));
    }

    // BMP DIB
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let dib_size = u32::from_le_bytes(bytes[14..18].try_into().ok()?);
        if dib_size == 12 {
            let w = u32::from(u16::from_le_bytes(bytes[18..20].try_into().ok()?));
            let h = u32::from(u16::from_le_bytes(bytes[20..22].try_into().ok()?));
            return (w > 0 && h > 0).then_some((w, h));
        } else if dib_size >= 40 {
            let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
            let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
            let wu = u32::try_from(w).ok()?;
            let hu = h.unsigned_abs();
            return (wu > 0 && hu > 0).then_some((wu, hu));
        }
    }

    // WebP (VP8 / VP8L / VP8X)
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        let chunk = &bytes[12..16];
        if chunk == b"VP8X" && bytes.len() >= 30 {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8L" && bytes.len() >= 25 && bytes[20] == 0x2F {
            let packed = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let w = (packed & 0x3FFF) + 1;
            let h = ((packed >> 14) & 0x3FFF) + 1;
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8 " && bytes.len() >= 30 {
            let payload = &bytes[20..];
            if payload.len() >= 10
                && (payload[0] & 0x01) == 0
                && payload[3] == 0x9D
                && payload[4] == 0x01
                && payload[5] == 0x2A
            {
                let w = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
                let h = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
                return (w > 0 && h > 0).then_some((w, h));
            }
        }
    }

    // ICO / CUR
    if bytes.len() >= 22
        && bytes[0..2] == [0, 0]
        && (bytes[2..4] == [1, 0] || bytes[2..4] == [2, 0])
    {
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        let mut best: Option<(u32, u32)> = None;
        for idx in 0..count.min(64) {
            let off = 6 + idx * 16;
            let Some(entry) = bytes.get(off..off + 16) else {
                break;
            };
            let w = if entry[0] == 0 {
                256
            } else {
                u32::from(entry[0])
            };
            let h = if entry[1] == 0 {
                256
            } else {
                u32::from(entry[1])
            };
            if best.is_none_or(|(bw, bh)| w * h > bw * bh) {
                best = Some((w, h));
            }
        }
        return best;
    }

    // JPEG SOF0 / SOF2 (+ EXIF orientation)
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        return parse_jpeg_dimensions(bytes);
    }

    None
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    let mut swapped = false;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Standalone markers with no length field
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        let len_bytes = bytes.get(i..i + 2)?;
        let seg_len = usize::from(u16::from_be_bytes([len_bytes[0], len_bytes[1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        let payload = &bytes[i + 2..i + seg_len];
        if marker == 0xE1
            && let Some(ori) = parse_exif_orientation(payload)
            && (5..=8).contains(&ori)
        {
            swapped = true;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && payload.len() >= 5 {
            let h = u32::from(u16::from_be_bytes([payload[1], payload[2]]));
            let w = u32::from(u16::from_be_bytes([payload[3], payload[4]]));
            if w > 0 && h > 0 {
                return Some(if swapped { (h, w) } else { (w, h) });
            }
            return None;
        }
        i += seg_len;
    }
    None
}

fn parse_exif_orientation(payload: &[u8]) -> Option<u16> {
    if !payload.starts_with(b"Exif\0\0") || payload.len() < 16 {
        return None;
    }
    let tiff = &payload[6..];
    let little = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read_u16 = |slice: &[u8]| -> Option<u16> {
        let arr: [u8; 2] = slice.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    };
    let read_u32 = |slice: &[u8]| -> Option<u32> {
        let arr: [u8; 4] = slice.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    };
    if read_u16(tiff.get(2..4)?)? != 42 {
        return None;
    }
    let ifd0_off = usize::try_from(read_u32(tiff.get(4..8)?)?).ok()?;
    let count = usize::from(read_u16(tiff.get(ifd0_off..ifd0_off + 2)?)?);
    for idx in 0..count.min(64) {
        let entry_off = ifd0_off + 2 + idx * 12;
        let entry = tiff.get(entry_off..entry_off + 12)?;
        if read_u16(&entry[0..2])? == 0x0112 {
            return read_u16(&entry[8..10]);
        }
    }
    None
}

// MARK: - DOCX Extraction

fn extract_docx_html(
    bytes: &[u8],
    registry: &mut PreviewResourceRegistry,
) -> Result<String, String> {
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("invalid zip: {e}"))?;
    if archive.len() > MAX_DOCX_ENTRIES {
        return Err("DOCX contains too many archive parts".to_string());
    }

    let mut remaining_xml = MAX_DOCX_TOTAL_XML;
    let rels_xml = read_zip_utf8_optional(
        &mut archive,
        "_rels/.rels",
        MAX_DOCX_RELS_XML,
        &mut remaining_xml,
    )?;
    let main_part = rels_xml
        .as_deref()
        .and_then(find_main_document_part)
        .unwrap_or_else(|| "word/document.xml".to_string());

    let doc_rels_name = {
        let p = Path::new(&main_part);
        let dir = p.parent().and_then(|d| d.to_str()).unwrap_or("");
        let file = p
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("document.xml");
        if dir.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{dir}/_rels/{file}.rels")
        }
    };
    let doc_rels_xml = read_zip_utf8_optional(
        &mut archive,
        &doc_rels_name,
        MAX_DOCX_RELS_XML,
        &mut remaining_xml,
    )?;
    let media_map = doc_rels_xml
        .as_deref()
        .map(|xml| parse_docx_media_rels(xml, &main_part))
        .unwrap_or_default();

    let doc_xml = read_zip_utf8_optional(
        &mut archive,
        &main_part,
        MAX_DOCX_MAIN_XML,
        &mut remaining_xml,
    )?
    .ok_or_else(|| format!("missing {main_part}"))?;

    let mut registered_media: HashMap<String, String> = HashMap::new();
    let mut att_count = 0usize;
    let mut att_total_bytes = 0usize;

    let mut register_media = |rel_id: &str| -> Option<String> {
        if let Some(existing) = registered_media.get(rel_id) {
            return Some(existing.clone());
        }
        let target_part = media_map.get(rel_id)?;
        if att_count >= MAX_DOCX_ATTACHMENTS {
            return None;
        }
        let img_bytes =
            read_zip_bytes_optional(&mut archive, target_part, MAX_DOCX_ATTACHMENT_BYTES as u64)
                .ok()??;
        if img_bytes.is_empty()
            || att_total_bytes + img_bytes.len() > MAX_DOCX_TOTAL_ATTACHMENT_BYTES
        {
            return None;
        }
        let ext = Path::new(target_part)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        let mime = sniff_raster_image_mime(&img_bytes, Some(ext))?;
        att_count += 1;
        att_total_bytes += img_bytes.len();
        let tok = generate_random_hex(12);
        let key = format!("res/{tok}");
        registry.insert(key, mime.to_string(), img_bytes);
        let url = format!("{PREVIEW_ORIGIN}/res/{tok}");
        registered_media.insert(rel_id.to_string(), url.clone());
        Some(url)
    };

    render_word_xml_to_html(&doc_xml, &mut register_media)
}

fn read_zip_bytes_optional<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, String> {
    let file = match archive.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(format!("open zip part {name}: {err}")),
    };
    if !file.is_file()
        || !matches!(
            file.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
        || file.size() > limit
    {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity((file.size() as usize).min(limit as usize));
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read zip part {name}: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("zip part {name} exceeded decompression cap"));
    }
    Ok(Some(bytes))
}

fn read_zip_utf8_optional<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    remaining: &mut u64,
) -> Result<Option<String>, String> {
    let effective = limit.min(*remaining);
    let Some(bytes) = read_zip_bytes_optional(archive, name, effective)? else {
        return Ok(None);
    };
    *remaining = remaining.saturating_sub(bytes.len() as u64);
    Ok(decode_html_text(&bytes))
}

fn find_main_document_part(rels_xml: &str) -> Option<String> {
    let mut reader = NsReader::from_str(rels_xml);
    reader.config_mut().expand_empty_elements = true;
    loop {
        let (_, event) = reader.read_resolved_event().ok()?;
        match event {
            Event::Start(node) if node.local_name().as_ref() == "Relationship" => {
                let mut rel_type = None;
                let mut target = None;
                let mut external = false;
                for attr in node.attributes().flatten() {
                    let key = attr.key.local_name();
                    let val = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .ok()
                        .map(|s| s.into_owned());
                    if key.as_ref() == "Type" {
                        rel_type = val;
                    } else if key.as_ref() == "Target" {
                        target = val;
                    } else if key.as_ref() == "TargetMode"
                        && val.as_deref().is_some_and(|v| v != "Internal")
                    {
                        external = true;
                    }
                }
                if !external
                    && matches!(
                        rel_type.as_deref(),
                        Some(
                            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"
                                | "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
                        )
                    )
                    && let Some(t) = target
                    && let Some(clean) = normalize_zip_rel_path("", &t)
                {
                    return Some(clean);
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => {}
        }
    }
    None
}

fn parse_docx_media_rels(rels_xml: &str, main_part: &str) -> HashMap<String, String> {
    let base_dir = Path::new(main_part)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("word");
    let mut map = HashMap::new();
    let mut reader = NsReader::from_str(rels_xml);
    reader.config_mut().expand_empty_elements = true;
    while let Ok((_, event)) = reader.read_resolved_event() {
        match event {
            Event::Start(node) if node.local_name().as_ref() == "Relationship" => {
                let mut id = None;
                let mut target = None;
                let mut rel_type = None;
                let mut external = false;
                for attr in node.attributes().flatten() {
                    let key = attr.key.local_name();
                    let val = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .ok()
                        .map(|s| s.into_owned());
                    match key.as_ref() {
                        "Id" => id = val,
                        "Target" => target = val,
                        "Type" => rel_type = val,
                        "TargetMode" if val.as_deref().is_some_and(|v| v != "Internal") => {
                            external = true;
                        }
                        _ => {}
                    }
                }
                if !external
                    && rel_type.as_deref().is_some_and(|t| t.ends_with("/image"))
                    && let (Some(id), Some(t)) = (id, target)
                    && let Some(norm) = normalize_zip_rel_path(base_dir, &t)
                {
                    map.insert(id, norm);
                }
            }
            Event::DocType(_) | Event::Eof => break,
            _ => {}
        }
    }
    map
}

fn normalize_zip_rel_path(base_dir: &str, target: &str) -> Option<String> {
    if target.contains(['\\', ':', '#', '?']) || target.chars().any(char::is_control) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    let raw = if let Some(stripped) = target.strip_prefix('/') {
        stripped
    } else {
        for seg in base_dir.split('/').filter(|s| !s.is_empty()) {
            parts.push(seg);
        }
        target
    };
    for seg in raw.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if seg == ".." {
            parts.pop()?;
        } else {
            parts.push(seg);
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[derive(Default)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

fn render_word_xml_to_html(
    xml: &str,
    register_media: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<String, String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;

    let mut out = String::new();
    let mut depth = 0usize;
    let mut in_body = false;
    let mut in_paragraph = false;
    let mut in_ppr = false;
    let mut in_run = false;
    let mut in_rpr = false;
    let mut in_text = false;
    let mut in_list = false;
    let mut is_list_item = false;
    let mut p_tag = String::from("p");
    let mut p_buf = String::new();
    let mut run_style = RunStyle::default();
    let mut run_buf = String::new();

    let flush_run = |p_buf: &mut String, run_buf: &mut String, style: &RunStyle| {
        if run_buf.is_empty() {
            return;
        }
        let mut snippet = std::mem::take(run_buf);
        if style.bold {
            snippet = format!("<strong>{snippet}</strong>");
        }
        if style.italic {
            snippet = format!("<em>{snippet}</em>");
        }
        if style.underline {
            snippet = format!("<u>{snippet}</u>");
        }
        if style.strike {
            snippet = format!("<del>{snippet}</del>");
        }
        p_buf.push_str(&snippet);
    };

    loop {
        let (ns, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("XML error: {e}"))?;
        let is_word = matches!(
            ns,
            ResolveResult::Bound(uri)
                if uri.0 == "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                    || uri.0 == "http://purl.oclc.org/ooxml/wordprocessingml/main"
        );
        match event {
            Event::Start(node) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err("DOCX XML nesting exceeded limit".to_string());
                }
                let local = node.local_name();
                if is_word && local.as_ref() == "body" {
                    in_body = true;
                    continue;
                }
                if !in_body {
                    continue;
                }
                if is_word {
                    match local.as_ref() {
                        "tbl" => {
                            if in_list {
                                out.push_str("</ul>");
                                in_list = false;
                            }
                            out.push_str("<div class=\"lumen-table-wrap\"><table><tbody>");
                        }
                        "tr" => out.push_str("<tr>"),
                        "tc" => out.push_str("<td>"),
                        "p" => {
                            in_paragraph = true;
                            p_tag = "p".to_string();
                            is_list_item = false;
                            p_buf.clear();
                        }
                        "pPr" if in_paragraph => in_ppr = true,
                        "pStyle" if in_ppr => {
                            for attr in node.attributes().flatten() {
                                if attr.key.local_name().as_ref() == "val"
                                    && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
                                {
                                    p_tag = docx_style_to_tag(&val);
                                }
                            }
                        }
                        "numPr" if in_ppr => {
                            is_list_item = true;
                        }
                        "r" if in_paragraph => {
                            in_run = true;
                            run_style = RunStyle::default();
                            run_buf.clear();
                        }
                        "rPr" if in_run => in_rpr = true,
                        "b" if in_rpr => run_style.bold = docx_toggle_attr(&node),
                        "i" if in_rpr => run_style.italic = docx_toggle_attr(&node),
                        "u" if in_rpr => {
                            let val = node
                                .attributes()
                                .flatten()
                                .find(|a| a.key.local_name().as_ref() == "val")
                                .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok());
                            run_style.underline = val.as_deref() != Some("none");
                        }
                        "strike" | "dstrike" if in_rpr => {
                            run_style.strike = docx_toggle_attr(&node);
                        }
                        "t" if in_run => in_text = true,
                        "tab" if in_run => run_buf.push_str("&emsp;"),
                        "br" | "cr" if in_run => run_buf.push_str("<br>"),
                        _ => {}
                    }
                } else if in_paragraph {
                    // DrawingML `<a:blip r:embed="rId...">` or VML `<v:imagedata r:id="rId...">`
                    let lname = local.as_ref();
                    if lname == "blip" || lname == "imagedata" {
                        let mut rel_id = None;
                        for attr in node.attributes().flatten() {
                            let key = attr.key.local_name();
                            if (key.as_ref() == "embed" || key.as_ref() == "id")
                                && let Ok(v) = attr.normalized_value(XmlVersion::Implicit1_0)
                            {
                                rel_id = Some(v.into_owned());
                                break;
                            }
                        }
                        if let Some(id) = rel_id {
                            if let Some(url) = register_media(&id) {
                                run_buf.push_str(&format!(
                                    "<img class=\"lumen-docx-img\" src=\"{}\" alt=\"Image\">",
                                    escape_html(&url)
                                ));
                            } else {
                                run_buf.push_str("<span class=\"lumen-img-fallback\">Image</span>");
                            }
                        }
                    }
                }
            }
            Event::End(node) => {
                let local = node.local_name();
                if in_body && is_word {
                    match local.as_ref() {
                        "body" => in_body = false,
                        "t" => in_text = false,
                        "rPr" => in_rpr = false,
                        "r" => {
                            flush_run(&mut p_buf, &mut run_buf, &run_style);
                            in_run = false;
                        }
                        "pPr" => in_ppr = false,
                        "p" => {
                            if is_list_item && p_tag == "p" {
                                if !in_list {
                                    out.push_str("<ul>");
                                    in_list = true;
                                }
                                out.push_str("<li>");
                                out.push_str(&p_buf);
                                out.push_str("</li>");
                            } else {
                                if in_list {
                                    out.push_str("</ul>");
                                    in_list = false;
                                }
                                let content = if p_buf.is_empty() { "&nbsp;" } else { &p_buf };
                                out.push_str(&format!("<{p_tag}>{content}</{p_tag}>"));
                            }
                            in_paragraph = false;
                        }
                        "tc" => {
                            if in_list {
                                out.push_str("</ul>");
                                in_list = false;
                            }
                            out.push_str("</td>");
                        }
                        "tr" => out.push_str("</tr>"),
                        "tbl" => out.push_str("</tbody></table></div>"),
                        _ => {}
                    }
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(text) if in_text => {
                run_buf.push_str(&escape_html(&text.xml10_content()));
            }
            Event::CData(text) if in_text => {
                run_buf.push_str(&escape_html(&text.xml10_content()));
            }
            Event::GeneralRef(reference) if in_text => {
                if let Some(ch) = reference
                    .resolve_char_ref()
                    .map_err(|e| format!("invalid XML char ref: {e}"))?
                {
                    let mut tmp = [0u8; 4];
                    run_buf.push_str(&escape_html(ch.encode_utf8(&mut tmp)));
                } else {
                    let name = reference.into_inner();
                    let resolved = resolve_xml_entity(&name)
                        .ok_or_else(|| "custom XML entities are forbidden".to_string())?;
                    run_buf.push_str(&escape_html(resolved));
                }
            }
            Event::DocType(_) => return Err("DTD is forbidden in DOCX XML".to_string()),
            Event::Eof => break,
            _ => {}
        }
    }
    if in_list {
        out.push_str("</ul>");
    }
    Ok(out)
}

fn docx_toggle_attr(node: &quick_xml::events::BytesStart<'_>) -> bool {
    for attr in node.attributes().flatten() {
        if attr.key.local_name().as_ref() == "val"
            && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        {
            return !matches!(val.as_ref(), "0" | "false" | "off");
        }
    }
    true
}

fn docx_style_to_tag(style: &str) -> String {
    let lower = style.to_ascii_lowercase();
    if lower == "title" {
        return "h1".to_string();
    }
    if lower == "subtitle" {
        return "h2".to_string();
    }
    for lvl in 1..=6 {
        if lower == format!("heading{lvl}")
            || lower == format!("heading {lvl}")
            || lower == format!("h{lvl}")
        {
            return format!("h{lvl}");
        }
    }
    "p".to_string()
}

// MARK: - Markdown Renderer

enum ResolvedImage {
    Local(String),
    Remote(String),
    BlockedCloud,
    Invalid,
}

struct LocalSiblingImageResolver<'a> {
    base_dir: &'a Path,
    canonical_base: Option<PathBuf>,
    registry: &'a mut PreviewResourceRegistry,
    resolved_cache: HashMap<PathBuf, String>,
}

impl<'a> LocalSiblingImageResolver<'a> {
    fn new(base_dir: &'a Path, registry: &'a mut PreviewResourceRegistry) -> Self {
        let canonical_base = fs::canonicalize(base_dir).ok();
        Self {
            base_dir,
            canonical_base,
            registry,
            resolved_cache: HashMap::new(),
        }
    }

    fn resolve(&mut self, raw: &str) -> ResolvedImage {
        let mut trimmed = decode_html_entities(raw).trim().to_string();
        if trimmed.starts_with('<') && trimmed.ends_with('>') && trimmed.len() >= 2 {
            trimmed = trimmed[1..trimmed.len() - 1].trim().to_string();
        }
        if trimmed.is_empty() {
            return ResolvedImage::Invalid;
        }
        let cleaned_scheme: String = trimmed
            .chars()
            .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
            .collect();
        let lower = cleaned_scheme.to_ascii_lowercase();

        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
        {
            return ResolvedImage::Remote(trimmed);
        }
        if lower.starts_with("javascript:")
            || lower.starts_with("vbscript:")
            || lower.starts_with("file:")
            || lower.starts_with("blob:")
            || lower.starts_with("lumen-local:")
        {
            return ResolvedImage::Invalid;
        }
        if lower.starts_with("data:") {
            return if is_safe_raster_data_uri(&trimmed) {
                ResolvedImage::Local(trimmed)
            } else {
                ResolvedImage::Invalid
            };
        }

        let path_only = trimmed.split(['?', '#']).next().unwrap_or("").trim();
        let decoded = percent_decode(path_only);
        if decoded.is_empty() || decoded.contains('\0') {
            return ResolvedImage::Invalid;
        }
        // Only relative sibling paths (no drive letters, no UNC, no absolute leading slash).
        let candidate_rel = Path::new(&decoded);
        if candidate_rel.is_absolute()
            || decoded.starts_with('/')
            || decoded.starts_with('\\')
            || decoded.contains(':')
        {
            return ResolvedImage::Invalid;
        }
        if candidate_rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            return ResolvedImage::Invalid;
        }

        let joined = self.base_dir.join(candidate_rel);
        if let Some(base_canon) = &self.canonical_base {
            // Check symlink/placeholder BEFORE canonicalize so we never materialize or follow symlinks!
            if is_path_cloud_placeholder_or_disallowed(&joined) {
                return ResolvedImage::BlockedCloud;
            }
            if let Ok(target_canon) = fs::canonicalize(&joined)
                && !target_canon.starts_with(base_canon)
            {
                return ResolvedImage::Invalid;
            }
        }

        if let Some(cached) = self.resolved_cache.get(&joined) {
            return ResolvedImage::Local(cached.clone());
        }

        match read_resident_bounded(&joined, MAX_IMAGE_BYTES) {
            ResidentRead::Placeholder { .. } => ResolvedImage::BlockedCloud,
            ResidentRead::Bytes(bytes) => {
                let ext = joined.extension().and_then(|e| e.to_str());
                let Some(mime) = sniff_raster_image_mime(&bytes, ext) else {
                    return ResolvedImage::Invalid;
                };
                let tok = generate_random_hex(12);
                let key = format!("res/{tok}");
                self.registry.insert(key, mime.to_string(), bytes);
                let url = format!("{PREVIEW_ORIGIN}/res/{tok}");
                self.resolved_cache.insert(joined, url.clone());
                ResolvedImage::Local(url)
            }
            ResidentRead::Header { .. } | ResidentRead::Unavailable(_) => ResolvedImage::Invalid,
        }
    }
}

struct MarkdownContext<'a> {
    resolver: LocalSiblingImageResolver<'a>,
    used_slugs: HashMap<String, usize>,
}

impl<'a> MarkdownContext<'a> {
    fn new(base_dir: &'a Path, registry: &'a mut PreviewResourceRegistry) -> Self {
        Self {
            resolver: LocalSiblingImageResolver::new(base_dir, registry),
            used_slugs: HashMap::new(),
        }
    }

    fn render_document(&mut self, md: &str) -> String {
        let normalized = md.replace("\r\n", "\n").replace('\r', "\n");
        let lines: Vec<String> = normalized.split('\n').map(str::to_string).collect();
        self.render_blocks(&lines)
    }

    fn make_slug(&mut self, text: &str) -> String {
        let plain = strip_inline_markers(text).to_ascii_lowercase();
        let mut slug = String::new();
        for ch in plain.chars() {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                slug.push(ch);
            } else if ch == ' ' || ch == '\t' {
                slug.push('-');
            }
        }
        let base = if slug.is_empty() {
            "section".to_string()
        } else {
            slug
        };
        let count = self.used_slugs.entry(base.clone()).or_insert(0);
        *count += 1;
        if *count == 1 {
            base
        } else {
            format!("{base}-{}", *count - 1)
        }
    }

    fn render_blocks(&mut self, lines: &[String]) -> String {
        let mut out = String::new();
        let mut i = 0usize;
        while i < lines.len() {
            let line = &lines[i];
            let trimmed = line.trim();
            if trimmed.is_empty() {
                i += 1;
                continue;
            }
            if trimmed.starts_with("<!--") {
                while i < lines.len() {
                    let has_end = lines[i].contains("-->");
                    i += 1;
                    if has_end {
                        break;
                    }
                }
                continue;
            }
            if let Some((marker, len, lang)) = parse_fence_open(trimmed) {
                i += 1;
                let mut code_lines = Vec::new();
                while i < lines.len() {
                    if is_fence_close(lines[i].trim(), marker, len) {
                        i += 1;
                        break;
                    }
                    code_lines.push(lines[i].as_str());
                    i += 1;
                }
                let lang_attr = if lang.is_empty() {
                    String::new()
                } else {
                    format!(" class=\"language-{}\"", escape_html(&lang))
                };
                out.push_str(&format!(
                    "<pre><code{lang_attr}>{}</code></pre>\n",
                    escape_html(&code_lines.join("\n"))
                ));
                continue;
            }
            if let Some((level, text)) = parse_atx_heading(trimmed) {
                let slug = self.make_slug(&text);
                let inner = self.render_inline(&text);
                out.push_str(&format!(
                    "<h{level} id=\"{}\">{inner}</h{level}>\n",
                    escape_html(&slug)
                ));
                i += 1;
                continue;
            }
            if is_horizontal_rule(trimmed) {
                out.push_str("<hr>\n");
                i += 1;
                continue;
            }
            if trimmed.starts_with('>') {
                let mut quote_lines = Vec::new();
                while i < lines.len() {
                    let qt = lines[i].trim();
                    if let Some(rest) = qt.strip_prefix('>') {
                        let cleaned = rest.strip_prefix(' ').unwrap_or(rest);
                        quote_lines.push(cleaned.to_string());
                        i += 1;
                    } else {
                        break;
                    }
                }
                let inner = self.render_blocks(&quote_lines);
                out.push_str(&format!("<blockquote>{inner}</blockquote>\n"));
                continue;
            }
            if i + 1 < lines.len()
                && let Some(aligns) = parse_table_separator(&lines[i + 1])
            {
                let headers = split_table_row(line);
                if !headers.is_empty() {
                    i += 2;
                    let mut rows = Vec::new();
                    while i < lines.len() {
                        let rtrim = lines[i].trim();
                        if rtrim.is_empty() || !rtrim.contains('|') {
                            break;
                        }
                        rows.push(split_table_row(&lines[i]));
                        i += 1;
                    }
                    out.push_str(&self.render_table(&headers, &aligns, &rows));
                    continue;
                }
            }
            if is_html_block_start(trimmed) {
                let block_tag = leading_html_tag_name(trimmed);
                let lower_trim = trimmed.to_ascii_lowercase();
                let single_closed = block_tag
                    .as_ref()
                    .is_some_and(|t| lower_trim.contains(&format!("</{t}>")));
                let mut block = vec![line.as_str()];
                i += 1;
                if !single_closed && !matches!(block_tag.as_deref(), Some("hr" | "br" | "img")) {
                    while i < lines.len() {
                        let nt = lines[i].trim();
                        if nt.is_empty() {
                            break;
                        }
                        block.push(lines[i].as_str());
                        i += 1;
                        if let Some(ref t) = block_tag
                            && nt.to_ascii_lowercase().contains(&format!("</{t}>"))
                        {
                            break;
                        }
                    }
                }
                let raw = block.join("\n");
                let sanitized =
                    HTMLSanitizer::sanitize(&raw, &mut |src| self.resolver.resolve(src));
                out.push_str(&sanitized);
                out.push('\n');
                continue;
            }
            if parse_list_marker(line).is_some() {
                let (list_html, next_i) = self.parse_list(lines, i);
                out.push_str(&list_html);
                i = next_i;
                continue;
            }
            if i + 1 < lines.len() {
                let next_trim = lines[i + 1].trim();
                if next_trim.len() >= 3 && next_trim.chars().all(|c| c == '=') {
                    let slug = self.make_slug(trimmed);
                    let inner = self.render_inline(trimmed);
                    out.push_str(&format!("<h1 id=\"{}\">{inner}</h1>\n", escape_html(&slug)));
                    i += 2;
                    continue;
                }
                if next_trim.len() >= 3 && next_trim.chars().all(|c| c == '-') {
                    let slug = self.make_slug(trimmed);
                    let inner = self.render_inline(trimmed);
                    out.push_str(&format!("<h2 id=\"{}\">{inner}</h2>\n", escape_html(&slug)));
                    i += 2;
                    continue;
                }
            }

            // Paragraph
            let mut para = vec![trimmed];
            i += 1;
            while i < lines.len() {
                let nt = lines[i].trim();
                if nt.is_empty()
                    || parse_fence_open(nt).is_some()
                    || parse_atx_heading(nt).is_some()
                    || is_horizontal_rule(nt)
                    || nt.starts_with('>')
                    || is_html_block_start(nt)
                    || parse_list_marker(&lines[i]).is_some()
                    || (i + 1 < lines.len() && parse_table_separator(&lines[i + 1]).is_some())
                {
                    break;
                }
                para.push(nt);
                i += 1;
            }
            let mut joined = String::new();
            for (idx, pline) in para.iter().enumerate() {
                if idx > 0 {
                    let prev = para[idx - 1];
                    if prev.ends_with("  ") || prev.ends_with('\\') {
                        if prev.ends_with('\\') && joined.ends_with('\\') {
                            joined.pop();
                        }
                        joined.push_str("<br>");
                    } else {
                        joined.push('\n');
                    }
                }
                joined.push_str(&self.render_inline(pline));
            }
            out.push_str(&format!("<p>{joined}</p>\n"));
        }
        out
    }

    fn render_table(
        &mut self,
        headers: &[String],
        aligns: &[TableAlign],
        rows: &[Vec<String>],
    ) -> String {
        let cols = headers.len().max(aligns.len());
        let align_attr = |c: usize| -> &'static str {
            match aligns.get(c).copied().unwrap_or(TableAlign::None) {
                TableAlign::None => "",
                TableAlign::Left => " class=\"lumen-align-left\"",
                TableAlign::Center => " class=\"lumen-align-center\"",
                TableAlign::Right => " class=\"lumen-align-right\"",
            }
        };
        let mut html = String::from("<div class=\"lumen-table-wrap\"><table><thead><tr>");
        for c in 0..cols {
            let cell = headers.get(c).map(String::as_str).unwrap_or("");
            html.push_str(&format!(
                "<th{}>{}</th>",
                align_attr(c),
                self.render_inline(cell)
            ));
        }
        html.push_str("</tr></thead><tbody>");
        for row in rows {
            html.push_str("<tr>");
            for c in 0..cols {
                let cell = row.get(c).map(String::as_str).unwrap_or("");
                html.push_str(&format!(
                    "<td{}>{}</td>",
                    align_attr(c),
                    self.render_inline(cell)
                ));
            }
            html.push_str("</tr>");
        }
        html.push_str("</tbody></table></div>\n");
        html
    }

    fn parse_list(&mut self, lines: &[String], start: usize) -> (String, usize) {
        let Some(first) = parse_list_marker(&lines[start]) else {
            return (String::new(), start);
        };
        let base_indent = first.indent;
        let ordered = first.ordered;
        let tag = if ordered { "ol" } else { "ul" };
        let start_attr = if ordered && first.start_number != 1 {
            format!(" start=\"{}\"", first.start_number)
        } else {
            String::new()
        };
        let mut html = format!("<{tag}{start_attr}>\n");
        let mut i = start;

        while i < lines.len() {
            let trimmed = lines[i].trim();
            if trimmed.is_empty() {
                if i + 1 < lines.len()
                    && let Some(next_m) = parse_list_marker(&lines[i + 1])
                    && next_m.indent == base_indent
                    && next_m.ordered == ordered
                {
                    i += 1;
                    continue;
                }
                break;
            }
            let Some(marker) = parse_list_marker(&lines[i]) else {
                break;
            };
            if marker.indent != base_indent || marker.ordered != ordered {
                break;
            }
            i += 1;
            let mut item_lines = vec![marker.content];
            let mut nested = String::new();
            while i < lines.len() {
                let nt = lines[i].trim();
                if nt.is_empty() {
                    break;
                }
                if let Some(sub) = parse_list_marker(&lines[i]) {
                    if sub.indent > base_indent {
                        let (sub_html, next_i) = self.parse_list(lines, i);
                        nested.push_str(&sub_html);
                        i = next_i;
                        continue;
                    } else {
                        break;
                    }
                }
                let leading = lines[i]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .count();
                if leading >= base_indent + 2 {
                    item_lines.push(nt.to_string());
                    i += 1;
                } else {
                    break;
                }
            }
            let task_prefix = match marker.task_checked {
                Some(true) => "<span class=\"lumen-task lumen-task-done\">✓</span>",
                Some(false) => "<span class=\"lumen-task\"></span>",
                None => "",
            };
            let body: Vec<String> = item_lines.iter().map(|s| self.render_inline(s)).collect();
            html.push_str(&format!(
                "<li>{task_prefix}{}{}</li>\n",
                body.join(" "),
                nested
            ));
        }
        html.push_str(&format!("</{tag}>\n"));
        (html, i)
    }

    fn render_inline(&mut self, input: &str) -> String {
        let chars: Vec<char> = input.chars().collect();
        let mut out = String::with_capacity(input.len() + 16);
        let mut i = 0usize;

        while i < chars.len() {
            let ch = chars[i];
            if ch == '\\' && i + 1 < chars.len() {
                let next = chars[i + 1];
                if "\\`*_{}[]()#+-.!|~<>\"'".contains(next) {
                    out.push_str(&escape_html(&next.to_string()));
                    i += 2;
                    continue;
                }
            }

            if ch == '`' {
                let mut ticks = 0usize;
                while i + ticks < chars.len() && chars[i + ticks] == '`' {
                    ticks += 1;
                }
                if let Some(close) = find_closing_ticks(&chars, i + ticks, ticks) {
                    let mut content: String = chars[i + ticks..close].iter().collect();
                    if content.len() >= 2
                        && content.starts_with(' ')
                        && content.ends_with(' ')
                        && content.chars().any(|c| c != ' ')
                    {
                        content = content[1..content.len() - 1].to_string();
                    }
                    out.push_str(&format!("<code>{}</code>", escape_html(&content)));
                    i = close + ticks;
                    continue;
                }
                for _ in 0..ticks {
                    out.push('`');
                }
                i += ticks;
                continue;
            }

            if ch == '!'
                && i + 1 < chars.len()
                && chars[i + 1] == '['
                && let Some((alt, url, title, next_i)) = parse_bracket_link(&chars, i + 1)
            {
                out.push_str(&self.render_image_node(&alt, &url, &title));
                i = next_i;
                continue;
            }

            if ch == '['
                && let Some((label, url, title, next_i)) = parse_bracket_link(&chars, i)
            {
                let inner = self.render_inline(&label);
                out.push_str(&format_inert_link(&inner, &url, &title));
                i = next_i;
                continue;
            }

            if ch == '<' {
                if let Some(rel_close) = chars[i..].iter().position(|&c| c == '>') {
                    let close = i + rel_close;
                    let inside: String = chars[i + 1..close].iter().collect();
                    let lower_inside = inside.to_ascii_lowercase();
                    if (lower_inside.starts_with("https://") || lower_inside.starts_with("http://"))
                        && !inside.contains(' ')
                    {
                        let esc = escape_html(&inside);
                        out.push_str(&format!(
                            "<span class=\"lumen-link\" data-lumen-url=\"{esc}\">{esc}</span>"
                        ));
                        i = close + 1;
                        continue;
                    }
                    let tag_snip: String = chars[i..=close].iter().collect();
                    if let Some(tag_name) = leading_html_tag_name(&tag_snip)
                        && DROPPED_CONTAINER_TAGS.contains(&tag_name.as_str())
                    {
                        let remainder: String = chars[i..].iter().collect();
                        let needle = format!("</{tag_name}>");
                        if let Some(pos) = remainder.to_ascii_lowercase().find(&needle) {
                            let consumed_chars = remainder[..pos + needle.len()].chars().count();
                            i += consumed_chars;
                        } else {
                            i = close + 1;
                        }
                        continue;
                    }
                    if is_likely_html_tag(&inside) {
                        out.push_str(&HTMLSanitizer::sanitize(&tag_snip, &mut |src| {
                            self.resolver.resolve(src)
                        }));
                        i = close + 1;
                        continue;
                    }
                }
                out.push_str("&lt;");
                i += 1;
                continue;
            }

            if ch == '~'
                && i + 1 < chars.len()
                && chars[i + 1] == '~'
                && let Some(end) = find_closing_delim(&chars, i + 2, '~', 2)
            {
                let inner: String = chars[i + 2..end].iter().collect();
                out.push_str(&format!("<del>{}</del>", self.render_inline(&inner)));
                i = end + 2;
                continue;
            }

            if ch == '*' || ch == '_' {
                let prev_word = i > 0 && chars[i - 1].is_alphanumeric();
                if ch == '_' && prev_word {
                    out.push(ch);
                    i += 1;
                    continue;
                }
                if i + 2 < chars.len()
                    && chars[i + 1] == ch
                    && chars[i + 2] == ch
                    && let Some(end) = find_closing_delim(&chars, i + 3, ch, 3)
                {
                    let inner: String = chars[i + 3..end].iter().collect();
                    out.push_str(&format!(
                        "<strong><em>{}</em></strong>",
                        self.render_inline(&inner)
                    ));
                    i = end + 3;
                    continue;
                }
                if i + 1 < chars.len()
                    && chars[i + 1] == ch
                    && let Some(end) = find_closing_delim(&chars, i + 2, ch, 2)
                {
                    let inner: String = chars[i + 2..end].iter().collect();
                    out.push_str(&format!("<strong>{}</strong>", self.render_inline(&inner)));
                    i = end + 2;
                    continue;
                }
                if let Some(end) = find_closing_delim(&chars, i + 1, ch, 1) {
                    let next_word = end + 1 < chars.len() && chars[end + 1].is_alphanumeric();
                    if !(ch == '_' && next_word) {
                        let inner: String = chars[i + 1..end].iter().collect();
                        out.push_str(&format!("<em>{}</em>", self.render_inline(&inner)));
                        i = end + 1;
                        continue;
                    }
                }
            }

            match ch {
                '&' => out.push_str("&amp;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                _ => out.push(ch),
            }
            i += 1;
        }
        out
    }

    fn render_image_node(&mut self, alt: &str, raw_url: &str, title: &str) -> String {
        match self.resolver.resolve(raw_url) {
            ResolvedImage::Local(safe_url) => {
                let title_attr = if title.is_empty() {
                    String::new()
                } else {
                    format!(" title=\"{}\"", escape_html(title))
                };
                format!(
                    "<img src=\"{}\" alt=\"{}\"{title_attr}>",
                    escape_html(&safe_url),
                    escape_html(alt)
                )
            }
            ResolvedImage::Remote(remote_url) => {
                let label = if alt.trim().is_empty() {
                    url_host(&remote_url).unwrap_or("Remote image").to_string()
                } else {
                    alt.trim().to_string()
                };
                format!(
                    "<span class=\"lumen-remote-badge\">{}</span>",
                    escape_html(&label)
                )
            }
            ResolvedImage::BlockedCloud => {
                let label = if alt.trim().is_empty() {
                    "Cloud image (not downloaded)"
                } else {
                    alt.trim()
                };
                format!(
                    "<span class=\"lumen-img-fallback\">{}</span>",
                    escape_html(label)
                )
            }
            ResolvedImage::Invalid => {
                if alt.trim().is_empty() {
                    String::new()
                } else {
                    format!(
                        "<span class=\"lumen-img-fallback\">{}</span>",
                        escape_html(alt.trim())
                    )
                }
            }
        }
    }
}

fn format_inert_link(inner_html: &str, raw_url: &str, title: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return inner_html.to_string();
    }
    let cleaned_scheme: String = trimmed
        .chars()
        .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
        .collect();
    let lower = cleaned_scheme.to_ascii_lowercase();
    if lower.starts_with("javascript:")
        || lower.starts_with("vbscript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
        || lower.starts_with("blob:")
    {
        return inner_html.to_string();
    }
    if trimmed.starts_with('#') {
        return format!("<a href=\"{}\">{inner_html}</a>", escape_html(trimmed));
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:")
    {
        let title_attr = if title.is_empty() {
            format!(" title=\"{}\"", escape_html(trimmed))
        } else {
            format!(" title=\"{}\"", escape_html(title))
        };
        return format!(
            "<span class=\"lumen-link\" data-lumen-url=\"{}\"{title_attr}>{inner_html}</span>",
            escape_html(trimmed)
        );
    }
    if !lower.contains(':') {
        return format!(
            "<span class=\"lumen-link\" data-lumen-url=\"{}\">{inner_html}</span>",
            escape_html(trimmed)
        );
    }
    inner_html.to_string()
}

fn strip_inline_markers(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(*c, '`' | '*' | '~' | '<' | '>'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn parse_fence_open(trimmed: &str) -> Option<(char, usize, String)> {
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = trimmed[count..].trim();
    if first == '`' && rest.contains('`') {
        return None;
    }
    let lang = rest.split_whitespace().next().unwrap_or("");
    let safe: String = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '-' | '_' | '+' | '#'))
        .collect();
    Some((first, count, safe))
}

fn is_fence_close(trimmed: &str, marker: char, min_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == marker).count();
    count >= min_len && count == trimmed.chars().count()
}

fn parse_atx_heading(trimmed: &str) -> Option<(usize, String)> {
    let hashes = trimmed.chars().take_while(|&c| c == '#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = &trimmed[hashes..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = rest.trim().to_string();
    while text.ends_with('#') {
        let without = text[..text.len() - 1].to_string();
        if without.is_empty() || without.ends_with([' ', '\t']) {
            text = without.trim().to_string();
        } else {
            break;
        }
    }
    Some((hashes, text))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let stripped: Vec<char> = trimmed
        .chars()
        .filter(|c| *c != ' ' && *c != '\t')
        .collect();
    stripped.len() >= 3
        && matches!(stripped[0], '-' | '*' | '_')
        && stripped.iter().all(|&c| c == stripped[0])
}

#[derive(Clone, Copy)]
enum TableAlign {
    None,
    Left,
    Center,
    Right,
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    let trimmed = line.trim();
    if !trimmed.contains('-') || !trimmed.contains('|') {
        return None;
    }
    let cells = split_table_row(trimmed);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for raw in cells {
        let cell = raw.trim();
        if cell.is_empty() {
            return None;
        }
        let sc = cell.starts_with(':');
        let ec = cell.ends_with(':');
        let start = usize::from(sc);
        let end = if ec && cell.len() > start {
            cell.len() - 1
        } else {
            cell.len()
        };
        let core = &cell[start..end];
        if core.is_empty() || !core.chars().all(|c| c == '-') {
            return None;
        }
        aligns.push(match (sc, ec) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            (true, false) => TableAlign::Left,
            (false, false) => TableAlign::None,
        });
    }
    Some(aligns)
}

fn split_table_row(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('|') {
        trimmed = rest;
    }
    if trimmed.ends_with('|') && !trimmed.ends_with("\\|") {
        trimmed = &trimmed[..trimmed.len() - 1];
    }
    let chars: Vec<char> = trimmed.chars().collect();
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() && chars[i + 1] == '|' {
            cur.push('|');
            i += 2;
            continue;
        }
        if ch == '`' {
            in_code = !in_code;
            cur.push(ch);
            i += 1;
            continue;
        }
        if ch == '|' && !in_code {
            cells.push(cur.trim().to_string());
            cur.clear();
            i += 1;
            continue;
        }
        cur.push(ch);
        i += 1;
    }
    cells.push(cur.trim().to_string());
    cells
}

struct ListMarker {
    indent: usize,
    ordered: bool,
    start_number: usize,
    content: String,
    task_checked: Option<bool>,
}

fn parse_list_marker(line: &str) -> Option<ListMarker> {
    let mut indent = 0usize;
    let mut byte_idx = 0usize;
    for (idx, ch) in line.char_indices() {
        match ch {
            ' ' => indent += 1,
            '\t' => indent += 2,
            _ => {
                byte_idx = idx;
                break;
            }
        }
    }
    let rest = &line[byte_idx..];
    if rest.is_empty() {
        return None;
    }
    if let Some(after) = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
        .or_else(|| rest.strip_prefix("-\t"))
        .or_else(|| rest.strip_prefix("*\t"))
        .or_else(|| rest.strip_prefix("+\t"))
    {
        let mut body = after.trim().to_string();
        let mut task = None;
        if let Some(b) = body.strip_prefix("[ ] ") {
            task = Some(false);
            body = b.to_string();
        } else if let Some(b) = body
            .strip_prefix("[x] ")
            .or_else(|| body.strip_prefix("[X] "))
        {
            task = Some(true);
            body = b.to_string();
        }
        return Some(ListMarker {
            indent,
            ordered: false,
            start_number: 1,
            content: body,
            task_checked: task,
        });
    }
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .take(9)
        .collect();
    if digits.is_empty() {
        return None;
    }
    let after_digits = &rest[digits.len()..];
    if let Some(body) = after_digits
        .strip_prefix(". ")
        .or_else(|| after_digits.strip_prefix(") "))
        .or_else(|| after_digits.strip_prefix(".\t"))
        .or_else(|| after_digits.strip_prefix(")\t"))
    {
        return Some(ListMarker {
            indent,
            ordered: true,
            start_number: digits.parse().unwrap_or(1),
            content: body.trim().to_string(),
            task_checked: None,
        });
    }
    None
}

fn leading_html_tag_name(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix('<')?;
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    (!name.is_empty()).then_some(name)
}

fn is_html_block_start(trimmed: &str) -> bool {
    let Some(name) = leading_html_tag_name(trimmed) else {
        return false;
    };
    matches!(
        name.as_str(),
        "p" | "div"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "picture"
            | "table"
            | "ul"
            | "ol"
            | "blockquote"
            | "pre"
            | "hr"
            | "figure"
            | "section"
            | "header"
            | "script"
            | "style"
            | "iframe"
            | "object"
            | "embed"
            | "svg"
            | "form"
    )
}

fn is_likely_html_tag(inside: &str) -> bool {
    let mut chars = inside.chars();
    match chars.next() {
        Some('/') => chars.next().is_some_and(|c| c.is_ascii_alphabetic()),
        Some('!') => true,
        Some(c) => c.is_ascii_alphabetic(),
        None => false,
    }
}

fn find_closing_ticks(chars: &[char], from: usize, count: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        if chars[i] == '`' {
            let mut run = 0usize;
            while i + run < chars.len() && chars[i + run] == '`' {
                run += 1;
            }
            if run == count {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn find_closing_delim(chars: &[char], from: usize, delim: char, count: usize) -> Option<usize> {
    if from >= chars.len() || chars[from].is_whitespace() {
        return None;
    }
    let mut i = from;
    while i + count <= chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == '`' {
            let mut ticks = 0usize;
            while i + ticks < chars.len() && chars[i + ticks] == '`' {
                ticks += 1;
            }
            if let Some(close) = find_closing_ticks(chars, i + ticks, ticks) {
                i = close + ticks;
                continue;
            }
            i += ticks;
            continue;
        }
        if (0..count).all(|k| chars[i + k] == delim) && i > from && !chars[i - 1].is_whitespace() {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_bracket_link(
    chars: &[char],
    open_bracket: usize,
) -> Option<(String, String, String, usize)> {
    let mut depth = 0usize;
    let mut i = open_bracket;
    let mut close_bracket = None;
    while i < chars.len() {
        if chars[i] == '\\' {
            i += 2;
            continue;
        }
        if chars[i] == '[' {
            depth += 1;
        } else if chars[i] == ']' {
            depth -= 1;
            if depth == 0 {
                close_bracket = Some(i);
                break;
            }
        }
        i += 1;
    }
    let cb = close_bracket?;
    if cb + 1 >= chars.len() || chars[cb + 1] != '(' {
        return None;
    }
    let mut paren_depth = 0usize;
    let mut j = cb + 1;
    let mut close_paren = None;
    while j < chars.len() {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '(' {
            paren_depth += 1;
        } else if chars[j] == ')' {
            paren_depth -= 1;
            if paren_depth == 0 {
                close_paren = Some(j);
                break;
            }
        }
        j += 1;
    }
    let cp = close_paren?;
    let label: String = chars[open_bracket + 1..cb].iter().collect();
    let dest_raw: String = chars[cb + 2..cp]
        .iter()
        .collect::<String>()
        .trim()
        .to_string();
    let (url, title) = split_link_dest_title(&dest_raw);
    Some((label, url, title, cp + 1))
}

fn split_link_dest_title(raw: &str) -> (String, String) {
    if let Some(after) = raw.strip_prefix('<')
        && let Some(gt) = after.find('>')
    {
        let url = after[..gt].to_string();
        let title = after[gt + 1..].trim().trim_matches(['"', '\'']).to_string();
        return (url, title);
    }
    if let Some(pos) = raw.find(char::is_whitespace) {
        let url = raw[..pos].to_string();
        let title = raw[pos..].trim().trim_matches(['"', '\'']).to_string();
        return (url, title);
    }
    (raw.to_string(), String::new())
}

// MARK: - Strict Allowlist HTML Sanitizer

const DROPPED_CONTAINER_TAGS: &[&str] = &[
    "script", "style", "iframe", "frame", "frameset", "object", "applet", "svg", "math",
    "noscript", "template", "form", "button", "textarea", "select", "option", "title", "head",
];

const DROPPED_VOID_TAGS: &[&str] = &["embed", "meta", "link", "base", "input"];

const ALLOWED_HTML_TAGS: &[&str] = &[
    "p",
    "div",
    "span",
    "br",
    "hr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "del",
    "ins",
    "sub",
    "sup",
    "small",
    "code",
    "pre",
    "kbd",
    "blockquote",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "colgroup",
    "col",
    "caption",
    "details",
    "summary",
    "picture",
    "source",
    "img",
    "a",
    "figure",
    "figcaption",
    "mark",
    "abbr",
    "q",
    "cite",
];

const VOID_HTML_TAGS: &[&str] = &["br", "hr", "img", "source", "col"];

struct HTMLSanitizer;

impl HTMLSanitizer {
    fn sanitize(html: &str, resolve_image: &mut dyn FnMut(&str) -> ResolvedImage) -> String {
        let chars: Vec<char> = html.chars().collect();
        let mut out = String::with_capacity(html.len());
        let mut i = 0usize;

        while i < chars.len() {
            if chars[i] != '<' {
                out.push(chars[i]);
                i += 1;
                continue;
            }
            if i + 3 < chars.len()
                && chars[i + 1] == '!'
                && chars[i + 2] == '-'
                && chars[i + 3] == '-'
            {
                if let Some(end) = find_char_seq(&chars, i + 4, &['-', '-', '>']) {
                    i = end + 3;
                } else {
                    break;
                }
                continue;
            }
            let Some(gt) = find_tag_end(&chars, i + 1) else {
                out.push_str("&lt;");
                i += 1;
                continue;
            };

            let raw_inside: String = chars[i + 1..gt]
                .iter()
                .collect::<String>()
                .trim()
                .to_string();
            i = gt + 1;
            if raw_inside.is_empty() || raw_inside.starts_with('!') || raw_inside.starts_with('?') {
                continue;
            }

            let is_closing = raw_inside.starts_with('/');
            let body = if is_closing {
                raw_inside[1..].trim()
            } else {
                raw_inside.as_str()
            };
            let (tag_name, attr_slice) = split_tag_name_and_attrs(body);
            let lower_tag = tag_name.to_ascii_lowercase();
            if lower_tag.is_empty() {
                continue;
            }

            if DROPPED_VOID_TAGS.contains(&lower_tag.as_str()) {
                continue;
            }

            if DROPPED_CONTAINER_TAGS.contains(&lower_tag.as_str()) {
                if !is_closing && !raw_inside.ends_with('/') {
                    i = find_closing_tag(&chars, i, &lower_tag);
                }
                continue;
            }

            if !ALLOWED_HTML_TAGS.contains(&lower_tag.as_str()) {
                continue;
            }

            if is_closing {
                if !VOID_HTML_TAGS.contains(&lower_tag.as_str()) {
                    out.push_str(&format!("</{lower_tag}>"));
                }
                continue;
            }

            let attrs = parse_html_attributes(attr_slice);
            if lower_tag == "img" {
                let raw_src = attrs.get("src").map(String::as_str).unwrap_or("");
                let alt = attrs.get("alt").map(String::as_str).unwrap_or("");
                match resolve_image(raw_src) {
                    ResolvedImage::Local(safe_url) => {
                        let mut rebuilt = format!("<img src=\"{}\"", escape_html(&safe_url));
                        if !alt.is_empty() {
                            rebuilt.push_str(&format!(" alt=\"{}\"", escape_html(alt)));
                        }
                        if let Some(w) = attrs.get("width").and_then(|v| sanitize_dim(v)) {
                            rebuilt.push_str(&format!(" width=\"{w}\""));
                        }
                        if let Some(h) = attrs.get("height").and_then(|v| sanitize_dim(v)) {
                            rebuilt.push_str(&format!(" height=\"{h}\""));
                        }
                        if let Some(t) = attrs.get("title").filter(|s| !s.is_empty()) {
                            rebuilt.push_str(&format!(" title=\"{}\"", escape_html(t)));
                        }
                        rebuilt.push('>');
                        out.push_str(&rebuilt);
                    }
                    ResolvedImage::Remote(remote_url) => {
                        let label = if alt.trim().is_empty() {
                            url_host(&remote_url).unwrap_or("Remote image")
                        } else {
                            alt.trim()
                        };
                        out.push_str(&format!(
                            "<span class=\"lumen-remote-badge\">{}</span>",
                            escape_html(label)
                        ));
                    }
                    ResolvedImage::BlockedCloud => {
                        let label = if alt.trim().is_empty() {
                            "Cloud image (not downloaded)"
                        } else {
                            alt.trim()
                        };
                        out.push_str(&format!(
                            "<span class=\"lumen-img-fallback\">{}</span>",
                            escape_html(label)
                        ));
                    }
                    ResolvedImage::Invalid => {
                        if !alt.trim().is_empty() {
                            out.push_str(&format!(
                                "<span class=\"lumen-img-fallback\">{}</span>",
                                escape_html(alt.trim())
                            ));
                        }
                    }
                }
                continue;
            }

            if lower_tag == "source" {
                let Some(raw_srcset) = attrs.get("srcset").filter(|s| !s.is_empty()) else {
                    continue;
                };
                let mut safe_entries = Vec::new();
                let mut blocked = false;
                for entry in raw_srcset.split(',') {
                    let parts: Vec<&str> = entry.split_whitespace().collect();
                    let Some(&first) = parts.first() else {
                        continue;
                    };
                    if let ResolvedImage::Local(safe_url) = resolve_image(first) {
                        if parts.len() >= 2 && is_safe_srcset_desc(parts[1]) {
                            safe_entries.push(format!("{safe_url} {}", parts[1]));
                        } else {
                            safe_entries.push(safe_url);
                        }
                    } else {
                        blocked = true;
                    }
                }
                if safe_entries.is_empty() || blocked {
                    continue;
                }
                let mut rebuilt = format!(
                    "<source srcset=\"{}\"",
                    escape_html(&safe_entries.join(", "))
                );
                if let Some(media) = attrs.get("media").filter(|m| is_safe_media_query(m)) {
                    rebuilt.push_str(&format!(" media=\"{}\"", escape_html(media)));
                }
                if let Some(mime) = attrs.get("type").filter(|m| is_safe_image_mime(m)) {
                    rebuilt.push_str(&format!(" type=\"{}\"", escape_html(mime)));
                }
                rebuilt.push('>');
                out.push_str(&rebuilt);
                continue;
            }

            if lower_tag == "a" {
                let raw_href = attrs.get("href").map(String::as_str).unwrap_or("");
                let cleaned_scheme: String = raw_href
                    .chars()
                    .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
                    .collect();
                let lower_href = cleaned_scheme.to_ascii_lowercase();
                if raw_href.trim().starts_with('#') {
                    out.push_str(&format!("<a href=\"{}\">", escape_html(raw_href.trim())));
                } else if lower_href.starts_with("http://")
                    || lower_href.starts_with("https://")
                    || lower_href.starts_with("mailto:")
                {
                    // Render external links inertly (no href navigation / prefetch) while preserving readable label.
                    out.push_str(&format!(
                        "<a class=\"lumen-link\" data-lumen-url=\"{}\">",
                        escape_html(raw_href.trim())
                    ));
                } else {
                    out.push_str("<a>");
                }
                continue;
            }

            let mut rebuilt = format!("<{lower_tag}");
            if let Some(align) = attrs
                .get("align")
                .map(|v| v.to_ascii_lowercase())
                .filter(|v| matches!(v.as_str(), "left" | "center" | "right" | "justify"))
            {
                rebuilt.push_str(&format!(" align=\"{align}\""));
            }
            if let Some(dir) = attrs
                .get("dir")
                .map(|v| v.to_ascii_lowercase())
                .filter(|v| matches!(v.as_str(), "ltr" | "rtl" | "auto"))
            {
                rebuilt.push_str(&format!(" dir=\"{dir}\""));
            }
            if let Some(title) = attrs.get("title").filter(|s| !s.is_empty()) {
                rebuilt.push_str(&format!(" title=\"{}\"", escape_html(title)));
            }
            if let Some(id) = attrs.get("id").filter(|s| is_safe_html_id(s)) {
                rebuilt.push_str(&format!(" id=\"{}\"", escape_html(id)));
            }
            if lower_tag == "td" || lower_tag == "th" {
                if let Some(n) = attrs
                    .get("colspan")
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|&n| n > 0 && n <= 100)
                {
                    rebuilt.push_str(&format!(" colspan=\"{n}\""));
                }
                if let Some(n) = attrs
                    .get("rowspan")
                    .and_then(|v| v.parse::<u32>().ok())
                    .filter(|&n| n > 0 && n <= 100)
                {
                    rebuilt.push_str(&format!(" rowspan=\"{n}\""));
                }
                if let Some(valign) = attrs
                    .get("valign")
                    .map(|v| v.to_ascii_lowercase())
                    .filter(|v| matches!(v.as_str(), "top" | "middle" | "bottom" | "baseline"))
                {
                    rebuilt.push_str(&format!(" valign=\"{valign}\""));
                }
            }
            if lower_tag == "ol"
                && let Some(n) = attrs.get("start").and_then(|v| v.parse::<i32>().ok())
            {
                rebuilt.push_str(&format!(" start=\"{n}\""));
            }
            if lower_tag == "details" && attrs.contains_key("open") {
                rebuilt.push_str(" open");
            }
            rebuilt.push('>');
            out.push_str(&rebuilt);
        }
        out
    }
}

fn find_char_seq(chars: &[char], from: usize, needle: &[char]) -> Option<usize> {
    if from + needle.len() > chars.len() {
        return None;
    }
    (from..=chars.len() - needle.len()).find(|&i| chars[i..i + needle.len()] == *needle)
}

fn find_tag_end(chars: &[char], from: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, &ch) in chars.iter().enumerate().skip(from) {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '>' {
            return Some(idx);
        }
    }
    None
}

fn find_closing_tag(chars: &[char], from: usize, tag_name: &str) -> usize {
    let target: Vec<char> = format!("</{tag_name}").chars().collect();
    let mut i = from;
    while i + target.len() < chars.len() {
        if chars[i] == '<'
            && chars[i + 1] == '/'
            && (2..target.len()).all(|k| chars[i + k].to_ascii_lowercase() == target[k])
        {
            let after = chars.get(i + target.len()).copied();
            if after.is_none_or(|c| c == '>' || c.is_whitespace() || c == '/') {
                let mut j = i + target.len();
                while j < chars.len() && chars[j] != '>' {
                    j += 1;
                }
                return if j < chars.len() { j + 1 } else { chars.len() };
            }
        }
        i += 1;
    }
    chars.len()
}

fn split_tag_name_and_attrs(raw: &str) -> (&str, &str) {
    let split_at = raw
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(raw.len());
    (&raw[..split_at], &raw[split_at..])
}

fn parse_html_attributes(slice: &str) -> HashMap<String, String> {
    let mut result = HashMap::new();
    let chars: Vec<char> = slice.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == '/') {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let mut name = String::new();
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '=' && chars[i] != '/' {
            name.push(chars[i]);
            i += 1;
        }
        let lower_name = name.to_ascii_lowercase();
        if lower_name.is_empty() {
            break;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if i < chars.len() && chars[i] == '=' {
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && (chars[i] == '"' || chars[i] == '\'') {
                let q = chars[i];
                i += 1;
                let start = i;
                while i < chars.len() && chars[i] != q {
                    i += 1;
                }
                let raw_val: String = chars[start..i].iter().collect();
                value = decode_html_entities(&raw_val);
                if i < chars.len() && chars[i] == q {
                    i += 1;
                }
            } else {
                let start = i;
                while i < chars.len() && !chars[i].is_whitespace() {
                    i += 1;
                }
                let raw_val: String = chars[start..i].iter().collect();
                value = decode_html_entities(&raw_val);
            }
        }
        if !lower_name.starts_with("on") {
            result.insert(lower_name, value);
        }
    }
    result
}

fn sanitize_dim(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 10 {
        return None;
    }
    if let Some(num) = trimmed.strip_suffix('%') {
        let v: u32 = num.parse().ok()?;
        return (1..=100).contains(&v).then(|| format!("{v}%"));
    }
    let stripped = trimmed.strip_suffix("px").unwrap_or(&trimmed);
    let v: u32 = stripped.parse().ok()?;
    (1..=4096).contains(&v).then(|| v.to_string())
}

fn is_safe_srcset_desc(desc: &str) -> bool {
    let Some(last) = desc.chars().last() else {
        return false;
    };
    if !(2..=8).contains(&desc.len()) || (last != 'x' && last != 'w') {
        return false;
    }
    let body = &desc[..desc.len() - 1];
    !body.is_empty() && body.chars().all(|c| c.is_ascii_digit() || c == '.')
}

fn is_safe_media_query(media: &str) -> bool {
    !media.is_empty()
        && media.len() <= 128
        && media.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, ' ' | '(' | ')' | ':' | '-' | '.' | ',' | '/')
        })
}

fn is_safe_image_mime(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/jpg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "image/x-icon"
    )
}

fn is_safe_raster_data_uri(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    let allowed = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/gif;base64,",
        "data:image/webp;base64,",
        "data:image/bmp;base64,",
    ];
    let Some(prefix) = allowed.iter().find(|&&p| lower.starts_with(p)) else {
        return false;
    };
    let payload = &uri[prefix.len()..];
    !payload.is_empty()
        && payload
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '\r' | '\n'))
}

fn is_safe_html_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id
            .chars()
            .any(|c| matches!(c, '"' | '\'' | '<' | '>') || c.is_whitespace())
}

// MARK: - Document Shell, Strict CSP & Highlight Helpers

fn build_csp_meta(nonce: &str) -> String {
    format!(
        "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {PREVIEW_ORIGIN} data:; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';\">"
    )
}

#[allow(clippy::too_many_arguments)]
fn wrap_and_register(
    path_str: &str,
    title: &str,
    format: &str,
    body_html: &str,
    body_class: &str,
    extra_css: &str,
    query: Option<&str>,
    precomputed_matches: Option<usize>,
    sheet_names: Vec<String>,
    active_sheet: usize,
    viewport_height: i32,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let nonce = generate_random_hex(16);
    let token = generate_random_hex(12);
    let needles = extract_query_needles(query);
    let match_count = precomputed_matches
        .unwrap_or_else(|| count_html_text_matches(body_html, &needles))
        .min(MAX_HIGHLIGHT_MARKS);
    let needles_json = encode_json_string_array(&needles);

    let csp = build_csp_meta(&nonce);
    let css = base_document_css();
    let combined_css = if extra_css.is_empty() {
        css.to_string()
    } else {
        format!("{extra_css}\n{css}")
    };

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
{csp}
<style nonce="{nonce}">
{combined_css}
</style>
</head>
<body class="{body_class}">
<main class="lumen-doc-body">
{body_html}
</main>
<script nonce="{nonce}">
(function() {{
  const needles = {needles_json};
  const root = document.querySelector('.lumen-doc-body') || document.body;
  const skipTags = new Set(['SCRIPT', 'STYLE', 'MARK', 'NOSCRIPT', 'TEXTAREA']);

  function shouldSkip(node) {{
    let el = node.parentElement;
    while (el && el !== root) {{
      if (skipTags.has(el.tagName)) return true;
      if (el.classList && (
        el.classList.contains('lumen-sheet-tabs') ||
        el.classList.contains('lumen-remote-badge') ||
        el.classList.contains('lumen-img-fallback') ||
        el.classList.contains('lumen-truncated-note') ||
        el.classList.contains('lumen-row-num') ||
        el.classList.contains('lumen-file-header') ||
        el.classList.contains('lumen-image-meta')
      )) return true;
      el = el.parentElement;
    }}
    return false;
  }}

  const sheetTabs = Array.from(document.querySelectorAll('.lumen-sheet-tab'));
  const sheetPanels = Array.from(document.querySelectorAll('.lumen-sheet-panel'));
  let activeSheetIndex = sheetPanels.findIndex((p) => p.classList.contains('is-active'));
  if (activeSheetIndex < 0 && sheetPanels.length > 0) activeSheetIndex = 0;

  function currentSheetName() {{
    if (activeSheetIndex < 0 || activeSheetIndex >= sheetPanels.length) return null;
    return sheetPanels[activeSheetIndex].getAttribute('data-sheet-name') || null;
  }}

  function selectSheet(idx) {{
    const numeric = Number(idx);
    if (!Number.isFinite(numeric) || numeric < 0 || numeric >= sheetPanels.length) return;
    activeSheetIndex = numeric;
    sheetTabs.forEach((tab, i) => {{
      const on = i === numeric;
      tab.classList.toggle('is-active', on);
      tab.setAttribute('aria-selected', on ? 'true' : 'false');
    }});
    sheetPanels.forEach((panel, i) => {{
      panel.classList.toggle('is-active', i === numeric);
    }});
    if (window.__lumenPreview) {{
      window.__lumenPreview.activeSheet = currentSheetName();
      window.__lumenPreview.activeSheetIndex = activeSheetIndex;
    }}
  }}

  sheetTabs.forEach((tab) => {{
    tab.addEventListener('click', () => {{
      selectSheet(Number(tab.getAttribute('data-sheet-idx')));
    }});
  }});

  try {{
    const urlSheet = new URLSearchParams(window.location.search).get('sheet');
    if (urlSheet !== null && sheetPanels.length > 0) {{
      const parsed = Number(urlSheet);
      if (Number.isInteger(parsed)) selectSheet(parsed);
    }}
  }} catch (_) {{}}

  function collectTextNodes() {{
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, null);
    const nodes = [];
    let cur;
    while ((cur = walker.nextNode())) {{
      if (!cur.nodeValue || !cur.nodeValue.trim()) continue;
      if (shouldSkip(cur)) continue;
      nodes.push(cur);
    }}
    return nodes;
  }}

  function findRanges(text, terms) {{
    const lower = text.toLowerCase();
    const found = [];
    for (let t = 0; t < terms.length; t++) {{
      const needle = terms[t].toLowerCase();
      if (!needle) continue;
      let pos = 0;
      while (pos < lower.length) {{
        const idx = lower.indexOf(needle, pos);
        if (idx === -1) break;
        const end = idx + needle.length;
        let overlap = false;
        for (let k = 0; k < found.length; k++) {{
          if (idx < found[k].end && end > found[k].start) {{ overlap = true; break; }}
        }}
        if (!overlap) found.push({{ start: idx, end: end }});
        pos = end;
      }}
    }}
    found.sort((a, b) => a.start - b.start);
    return found;
  }}

  function applyHighlights(terms) {{
    const existing = Array.from(document.querySelectorAll('mark.lumen-hit'));
    if (!terms || terms.length === 0) return existing;
    const nodes = collectTextNodes();
    const marks = existing.slice();
    const maxMarks = {MAX_HIGHLIGHT_MARKS};
    for (let i = 0; i < nodes.length && marks.length < maxMarks; i++) {{
      const node = nodes[i];
      const text = node.nodeValue || '';
      const ranges = findRanges(text, terms);
      if (ranges.length === 0) continue;
      const frag = document.createDocumentFragment();
      let cursor = 0;
      for (let r = 0; r < ranges.length && marks.length < maxMarks; r++) {{
        const range = ranges[r];
        if (range.start > cursor) {{
          frag.appendChild(document.createTextNode(text.slice(cursor, range.start)));
        }}
        const mark = document.createElement('mark');
        mark.className = 'lumen-hit';
        mark.textContent = text.slice(range.start, range.end);
        frag.appendChild(mark);
        marks.push(mark);
        cursor = range.end;
      }}
      if (cursor < text.length) {{
        frag.appendChild(document.createTextNode(text.slice(cursor)));
      }}
      if (node.parentNode) node.parentNode.replaceChild(frag, node);
    }}
    return marks;
  }}

  const hits = applyHighlights(needles);
  let activeIndex = hits.length > 0 ? 0 : -1;

  function focusHit(idx, smooth) {{
    if (hits.length === 0) return;
    const wrapped = ((idx % hits.length) + hits.length) % hits.length;
    if (activeIndex >= 0 && activeIndex < hits.length) {{
      hits[activeIndex].classList.remove('lumen-hit-active');
    }}
    activeIndex = wrapped;
    const target = hits[activeIndex];
    target.classList.add('lumen-hit-active');
    const panel = target.closest('.lumen-sheet-panel');
    if (panel) {{
      const sheetIdx = Number(panel.getAttribute('data-sheet-idx'));
      if (Number.isFinite(sheetIdx) && sheetIdx !== activeSheetIndex) selectSheet(sheetIdx);
    }}
    if (typeof target.scrollIntoView === 'function') {{
      target.scrollIntoView({{ block: 'center', inline: 'nearest', behavior: smooth ? 'smooth' : 'instant' }});
    }}
    if (window.__lumenPreview) {{
      window.__lumenPreview.activeIndex = activeIndex;
      window.__lumenPreview.activeSheet = currentSheetName();
      window.__lumenPreview.activeSheetIndex = activeSheetIndex;
    }}
  }}

  function scrollToHash(rawHash) {{
    const clean = String(rawHash || '').replace(/^#/, '');
    if (!clean) return false;
    const target = document.getElementById(clean);
    if (target && typeof target.scrollIntoView === 'function') {{
      target.scrollIntoView({{ block: 'start', inline: 'nearest', behavior: 'smooth' }});
      return true;
    }}
    return false;
  }}

  window.__lumenPreview = {{
    matchCount: hits.length,
    activeIndex: activeIndex,
    activeSheet: currentSheetName(),
    activeSheetIndex: activeSheetIndex,
    jump: function(delta) {{
      if (hits.length === 0) return -1;
      focusHit(activeIndex + Number(delta || 0), true);
      return activeIndex;
    }},
    selectSheet: selectSheet,
    scrollToHash: scrollToHash
  }};

  if (hits.length > 0) focusHit(0, false);
}})();
</script>
</body>
</html>"#
    );

    let key = format!("doc/{token}");
    registry.insert(
        key,
        "text/html; charset=utf-8".to_string(),
        html.into_bytes(),
    );
    let url = format!("{PREVIEW_ORIGIN}/doc/{token}");

    PreviewOutcome::Ready(PreviewPayload {
        path: path_str.to_string(),
        title: title.to_string(),
        format: format.to_string(),
        token,
        url,
        csp_nonce: nonce,
        viewport_height,
        match_count,
        sheet_names,
        active_sheet,
    })
}

fn base_document_css() -> &'static str {
    r#":root {
  color-scheme: light dark;
  --bg: #ffffff;
  --surface: #ffffff;
  --surface-subtle: #f6f7f9;
  --surface-code: #f4f5f7;
  --text: #1d1d1f;
  --text-secondary: #5c6370;
  --border: rgba(0, 0, 0, 0.11);
  --border-soft: rgba(0, 0, 0, 0.06);
  --accent: #0a66e0;
  --badge-bg: rgba(15, 23, 42, 0.07);
  --badge-border: rgba(15, 23, 42, 0.14);
  --badge-text: #334155;
  --hit-bg: rgba(255, 208, 56, 0.45);
  --hit-text: #1d1d1f;
  --hit-active-bg: #fbbf24;
  --hit-active-text: #111827;
  --hit-active-ring: #d97706;
  --table-cell: #ffffff;
  --table-stripe: #f8f9fb;
  --table-head: #f2f4f7;
  --paper-stage: #f2f3f5;
  --shadow-paper: 0 1px 4px rgba(0, 0, 0, 0.08), 0 6px 20px rgba(0, 0, 0, 0.05);
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #1c1e22;
    --surface: #25282e;
    --surface-subtle: #262930;
    --surface-code: #15171b;
    --text: #eceef2;
    --text-secondary: #9aa2b1;
    --border: rgba(255, 255, 255, 0.14);
    --border-soft: rgba(255, 255, 255, 0.09);
    --accent: #58a6ff;
    --badge-bg: rgba(255, 255, 255, 0.09);
    --badge-border: rgba(255, 255, 255, 0.16);
    --badge-text: #d6dce6;
    --hit-bg: rgba(251, 191, 36, 0.32);
    --hit-text: #fef3c7;
    --hit-active-bg: #f59e0b;
    --hit-active-text: #111827;
    --hit-active-ring: #fde68a;
    --table-cell: #1c1e22;
    --table-stripe: #22252b;
    --table-head: #282b32;
    --paper-stage: #17181c;
    --shadow-paper: 0 2px 10px rgba(0, 0, 0, 0.42);
  }
}
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  background: var(--bg);
  color: var(--text);
  font-family: "Segoe UI", "Microsoft YaHei UI", -apple-system, BlinkMacSystemFont, "PingFang SC", sans-serif;
  font-size: 13.5px;
  line-height: 1.65;
  overflow-wrap: break-word;
}
.lumen-doc-body { width: 100%; }
.lumen-markdown, .lumen-html-doc {
  max-width: 820px;
  margin: 0 auto;
  padding: 16px 20px 48px;
}
.lumen-markdown > :first-child { margin-top: 0; }
.lumen-markdown h1, .lumen-markdown h2, .lumen-markdown h3, .lumen-markdown h4 {
  margin: 1.2em 0 0.5em;
  font-weight: 650;
  line-height: 1.3;
}
.lumen-markdown h1 { font-size: 1.55em; padding-bottom: 0.28em; border-bottom: 1px solid var(--border-soft); }
.lumen-markdown h2 { font-size: 1.28em; padding-bottom: 0.22em; border-bottom: 1px solid var(--border-soft); }
.lumen-markdown h3 { font-size: 1.1em; }
.lumen-markdown p { margin: 0.7em 0; }
.lumen-link { color: var(--accent); text-decoration: underline dotted; cursor: default; }
.lumen-markdown a { color: var(--accent); text-decoration: none; }
.lumen-markdown hr { border: 0; border-top: 1px solid var(--border); margin: 1.3em 0; }
.lumen-markdown img, .lumen-html-doc img { max-width: 100%; height: auto; border-radius: 8px; }
.lumen-markdown ul, .lumen-markdown ol { margin: 0.6em 0; padding-left: 1.5em; }
.lumen-markdown li { margin: 0.25em 0; }
.lumen-markdown blockquote {
  margin: 0.9em 0;
  padding: 0.5em 0.9em;
  border-left: 3px solid var(--accent);
  background: var(--surface-subtle);
  border-radius: 0 6px 6px 0;
  color: var(--text-secondary);
}
.lumen-markdown code {
  font-family: "Cascadia Mono", Consolas, "SF Mono", Menlo, monospace;
  font-size: 0.89em;
  padding: 0.14em 0.36em;
  border-radius: 5px;
  background: var(--surface-code);
  border: 1px solid var(--border-soft);
}
.lumen-markdown pre {
  margin: 0.85em 0;
  padding: 11px 13px;
  border-radius: 8px;
  background: var(--surface-code);
  border: 1px solid var(--border-soft);
  overflow-x: auto;
  line-height: 1.5;
}
.lumen-markdown pre code { padding: 0; border: 0; background: transparent; font-size: 12px; display: block; }
.lumen-table-wrap { width: 100%; overflow-x: auto; margin: 0.9em 0; border: 1px solid var(--border); border-radius: 8px; }
.lumen-markdown table, .lumen-paper-sheet table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
.lumen-markdown th, .lumen-markdown td, .lumen-paper-sheet th, .lumen-paper-sheet td {
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-soft);
  border-right: 1px solid var(--border-soft);
  vertical-align: top;
}
.lumen-markdown th { background: var(--table-head); font-weight: 600; text-align: left; }
.lumen-align-left { text-align: left; }
.lumen-align-center { text-align: center; }
.lumen-align-right { text-align: right; }
.lumen-task {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  margin-right: 6px;
  border-radius: 3.5px;
  border: 1px solid var(--border);
  font-size: 10px;
}
.lumen-task-done { background: var(--accent); border-color: var(--accent); color: #ffffff; }
.lumen-remote-badge, .lumen-img-fallback {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  margin: 2px 3px;
  border-radius: 999px;
  background: var(--badge-bg);
  border: 1px solid var(--badge-border);
  color: var(--badge-text);
  font-size: 11px;
  font-weight: 500;
}
.lumen-mode-word { background: var(--paper-stage); }
.lumen-paper-stage { padding: 14px 16px 48px; }
.lumen-paper-sheet {
  max-width: 780px;
  margin: 0 auto;
  padding: 22px 26px;
  background: var(--surface);
  color: var(--text);
  border-radius: 8px;
  box-shadow: var(--shadow-paper);
  line-height: 1.6;
}
.lumen-docx-img { max-width: 100%; height: auto; border-radius: 4px; }
.lumen-pdf-header { display: flex; align-items: center; justify-content: space-between; margin-bottom: 10px; }
.lumen-pdf-title { margin: 0 0 12px; font-size: 15.5px; font-weight: 650; }
.lumen-pdf-excerpt { white-space: pre-wrap; font-size: 13px; line-height: 1.65; }
.lumen-pdf-empty { color: var(--text-secondary); font-size: 13px; }
.lumen-mode-spreadsheet { font-size: 12.5px; overflow: hidden; }
.lumen-sheet-shell { display: flex; flex-direction: column; height: 100vh; overflow: hidden; background: var(--bg); }
.lumen-sheet-tabs {
  flex: 0 0 auto;
  display: flex;
  gap: 4px;
  padding: 8px 12px;
  overflow-x: auto;
  background: var(--table-head);
  border-bottom: 1px solid var(--border);
}
.lumen-sheet-tab {
  appearance: none;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  padding: 4px 11px;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 500;
  white-space: nowrap;
  cursor: pointer;
}
.lumen-sheet-tab.is-active {
  background: var(--surface);
  color: var(--text);
  border-color: var(--border);
  font-weight: 600;
}
.lumen-sheet-panel { display: none; flex: 1 1 auto; min-height: 0; overflow: auto; background: var(--bg); padding-bottom: 44px; }
.lumen-sheet-panel.is-active { display: block; }
.lumen-sheet-empty { padding: 24px 16px; color: var(--text-secondary); }
.lumen-sheet-wrap { width: 100%; }
.lumen-grid-table { width: 100%; border-collapse: separate; border-spacing: 0; font-variant-numeric: tabular-nums; background: var(--table-cell); }
.lumen-grid-table th, .lumen-grid-table td {
  padding: 6px 10px;
  border-right: 1px solid var(--border-soft);
  border-bottom: 1px solid var(--border-soft);
  white-space: pre-wrap;
  word-break: break-word;
  max-width: 320px;
  vertical-align: top;
}
.lumen-grid-table thead th { position: sticky; top: 0; z-index: 10; background: var(--table-head); font-weight: 600; text-align: left; color: var(--text-secondary); border-bottom: 1px solid var(--border); }
.lumen-grid-table .lumen-row-num { width: 40px; min-width: 40px; text-align: right; color: var(--text-secondary); background: var(--table-head); user-select: none; }
.lumen-grid-table tbody td:not(.lumen-row-num) { background: var(--table-cell); color: var(--text); }
.lumen-grid-table tbody tr:nth-child(even) td:not(.lumen-row-num) { background: var(--table-stripe); }
.lumen-grid-table tr.lumen-first-row td:not(.lumen-row-num) { font-weight: 600; }
.lumen-grid-table td.lumen-num { text-align: right; }
.lumen-truncated-note { padding: 10px 14px; font-size: 11.5px; color: var(--text-secondary); }
.lumen-file-header {
  position: sticky;
  top: 0;
  z-index: 10;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 7px 14px;
  background: var(--table-head);
  border-bottom: 1px solid var(--border-soft);
  font-size: 11.5px;
  color: var(--text-secondary);
}
.lumen-file-name { font-weight: 600; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lumen-code-view {
  margin: 0;
  padding: 10px 0 48px;
  font-family: "Cascadia Mono", Consolas, "SF Mono", Menlo, monospace;
  font-size: 12px;
  line-height: 1.56;
  overflow-x: auto;
  counter-reset: line;
}
.lumen-code-line { display: block; padding: 0 14px 0 0; white-space: pre; }
.lumen-code-line::before {
  counter-increment: line;
  content: counter(line);
  display: inline-block;
  width: 44px;
  padding-right: 12px;
  margin-right: 10px;
  text-align: right;
  color: var(--text-secondary);
  opacity: 0.65;
  border-right: 1px solid var(--border-soft);
  user-select: none;
}
.lumen-plain-prose { padding: 14px 18px 48px; white-space: pre-wrap; word-break: break-word; font-size: 13px; line-height: 1.65; }
.lumen-image-stage {
  min-height: 100vh;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 16px;
  background: var(--bg);
}
.lumen-image-fit {
  max-width: 100%;
  max-height: calc(100vh - 54px);
  width: auto;
  height: auto;
  object-fit: contain;
  border-radius: 6px;
}
.lumen-image-meta { font-size: 11.5px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
mark.lumen-hit { background: var(--hit-bg); color: var(--hit-text); padding: 0.04em 0.14em; border-radius: 3px; }
mark.lumen-hit.lumen-hit-active { background: var(--hit-active-bg); color: var(--hit-active-text); box-shadow: 0 0 0 1.5px var(--hit-active-ring); }"#
}

// MARK: - Text, Query & Utility Helpers

fn file_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

fn decode_utf8_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    std::str::from_utf8(slice).ok().map(str::to_string)
}

fn decode_html_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let decoded = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        String::from_utf16(&units).ok()?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .collect();
        String::from_utf16(&units).ok()?
    } else {
        let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        String::from_utf8_lossy(slice).into_owned()
    };
    let clean = decoded.replace('\0', "");
    (!clean.trim().is_empty()).then_some(clean)
}

fn decode_html_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi) = bytes[i..]
                .iter()
                .position(|&b| b == b';')
                .filter(|&p| p <= 12)
        {
            let entity = &value[i + 1..i + semi];
            if let Some(decoded) = match entity {
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "lt" => Some('<'),
                "gt" => Some('>'),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            } {
                out.push(decoded);
                i += semi + 1;
                continue;
            }
        }
        let ch = value[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn percent_decode(input: &str) -> String {
    let mut out = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("//"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then_some(host)
}

fn parse_delimited(
    input: &str,
    delimiter: char,
    max_rows: usize,
    max_cols: usize,
) -> (Vec<Vec<String>>, bool) {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut truncated = false;
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;

    let finish_field = |current_row: &mut Vec<String>, field: &mut String, truncated: &mut bool| {
        if current_row.len() < max_cols {
            current_row.push(std::mem::take(field));
        } else {
            *truncated = true;
            field.clear();
        }
    };

    while i < chars.len() {
        if rows.len() >= max_rows {
            truncated = true;
            break;
        }
        let ch = chars[i];
        if in_quotes {
            if ch == '"' {
                if i + 1 < chars.len() && chars[i + 1] == '"' {
                    field.push('"');
                    i += 2;
                } else {
                    in_quotes = false;
                    i += 1;
                }
            } else {
                field.push(ch);
                i += 1;
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
            i += 1;
        } else if ch == delimiter {
            finish_field(&mut current_row, &mut field, &mut truncated);
            i += 1;
        } else if ch == '\r' || ch == '\n' {
            if ch == '\r' && i + 1 < chars.len() && chars[i + 1] == '\n' {
                i += 2;
            } else {
                i += 1;
            }
            finish_field(&mut current_row, &mut field, &mut truncated);
            if rows.len() < max_rows {
                rows.push(std::mem::take(&mut current_row));
            } else {
                truncated = true;
                current_row.clear();
            }
        } else {
            field.push(ch);
            i += 1;
        }
    }

    if !field.is_empty() || !current_row.is_empty() {
        finish_field(&mut current_row, &mut field, &mut truncated);
        if rows.len() < max_rows {
            rows.push(current_row);
        } else {
            truncated = true;
        }
    }

    (rows, truncated)
}

fn excel_column_name(mut index: usize) -> String {
    let mut letters = Vec::new();
    loop {
        let rem = (index % 26) as u8;
        letters.push((b'A' + rem) as char);
        if index < 26 {
            break;
        }
        index = (index / 26) - 1;
    }
    letters.into_iter().rev().collect()
}

fn is_numeric_cell(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return false;
    }
    let mut s = trimmed;
    for prefix in ["¥", "$", "€", "£", "+", "-"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest;
            break;
        }
    }
    s = s.strip_suffix('%').unwrap_or(s);
    let cleaned = s.replace(',', "");
    if cleaned.is_empty() {
        return false;
    }
    let mut saw_digit = false;
    let mut saw_dot = false;
    for ch in cleaned.chars() {
        if ch.is_ascii_digit() {
            saw_digit = true;
        } else if ch == '.' && !saw_dot {
            saw_dot = true;
        } else {
            return false;
        }
    }
    saw_digit
}

fn extract_query_needles(query: Option<&str>) -> Vec<String> {
    let Some(raw) = query.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let mut tokens: Vec<String> = raw
        .split_whitespace()
        .map(|w| w.trim_matches(['"', '\'', '“', '”', '‘', '’']).to_string())
        .filter(|t| {
            let l = t.to_ascii_lowercase();
            !l.is_empty()
                && !l.starts_with("kind:")
                && !l.starts_with("path:")
                && !l.starts_with("ext:")
                && !t.starts_with('/')
                && !t.starts_with("~/")
        })
        .collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let phrase = tokens.join(" ");
    if phrase.chars().count() >= 2 || contains_cjk(&phrase) {
        let key = phrase.to_lowercase();
        if seen.insert(key) {
            out.push(phrase);
        }
    }
    tokens.sort_by_key(|t| std::cmp::Reverse(t.len()));
    for tok in tokens {
        let min_chars = if contains_cjk(&tok) { 1 } else { 2 };
        if tok.chars().count() >= min_chars && seen.insert(tok.to_lowercase()) && out.len() < 16 {
            out.push(tok);
        }
    }
    out
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|ch| {
        matches!(
            ch as u32,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
        )
    })
}

fn highlight_text_to_html(
    text: &str,
    needles: &[String],
    match_count: &mut usize,
    active_set: &mut bool,
) -> String {
    if needles.is_empty() || *match_count >= MAX_HIGHLIGHT_MARKS {
        return escape_html(text);
    }
    let lower = text.to_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for needle in needles {
        let nl = needle.to_lowercase();
        if nl.is_empty() {
            continue;
        }
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(&nl) {
            let start = pos + rel;
            let end = start + nl.len();
            if text.is_char_boundary(start)
                && text.is_char_boundary(end)
                && !ranges.iter().any(|&(s, e)| start < e && end > s)
            {
                ranges.push((start, end));
            }
            pos = end;
        }
    }
    if ranges.is_empty() {
        return escape_html(text);
    }
    ranges.sort_by_key(|r| r.0);

    let mut out = String::with_capacity(text.len() + ranges.len() * 32);
    let mut cursor = 0usize;
    for (start, end) in ranges {
        if *match_count >= MAX_HIGHLIGHT_MARKS {
            break;
        }
        if start > cursor {
            out.push_str(&escape_html(&text[cursor..start]));
        }
        let cls = if !*active_set {
            *active_set = true;
            "lumen-hit lumen-hit-active"
        } else {
            "lumen-hit"
        };
        out.push_str(&format!(
            "<mark class=\"{cls}\">{}</mark>",
            escape_html(&text[start..end])
        ));
        *match_count += 1;
        cursor = end;
    }
    if cursor < text.len() {
        out.push_str(&escape_html(&text[cursor..]));
    }
    out
}

fn count_html_text_matches(html: &str, needles: &[String]) -> usize {
    if needles.is_empty() {
        return 0;
    }
    let mut plain = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            plain.push(' ');
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            plain.push(ch);
        }
    }
    let decoded = decode_html_entities(&plain);
    let lower = decoded.to_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for needle in needles {
        let nl = needle.to_lowercase();
        if nl.is_empty() {
            continue;
        }
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(&nl) {
            let start = pos + rel;
            let end = start + nl.len();
            if !ranges.iter().any(|&(s, e)| start < e && end > s) {
                ranges.push((start, end));
                if ranges.len() >= MAX_HIGHLIGHT_MARKS {
                    return ranges.len();
                }
            }
            pos = end;
        }
    }
    ranges.len()
}

fn encode_json_string_array(values: &[String]) -> String {
    serde_json::to_string(values)
        .unwrap_or_else(|_| "[]".to_string())
        .replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn escape_html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn generate_random_hex(byte_count: usize) -> String {
    let mut buf = vec![0u8; byte_count];
    if !fill_os_random(&mut buf) {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        for chunk in buf.chunks_mut(8) {
            let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u64(seq);
            let bytes = hasher.finish().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
    let mut hex = String::with_capacity(byte_count * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[cfg(unix)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .is_ok()
}

#[cfg(windows)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut core::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let Ok(len) = u32::try_from(buf.len()) else {
        return false;
    };
    unsafe {
        BCryptGenRandom(
            core::ptr::null_mut(),
            buf.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        ) == 0
    }
}

#[cfg(not(any(unix, windows)))]
fn fill_os_random(_buf: &mut [u8]) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
            let base =
                fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
            let dir = base.join(format!(
                "lumen-win-preview-test-{label}-{}-{seq}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn doc_html<'a>(registry: &'a PreviewResourceRegistry, payload: &PreviewPayload) -> &'a str {
        let key = format!("doc/{}", payload.token);
        let (mime, bytes) = registry.get(&key).expect("registered doc HTML");
        assert!(mime.starts_with("text/html"));
        std::str::from_utf8(bytes).expect("valid UTF-8 preview HTML")
    }

    #[test]
    fn allowed_webview_url_enforces_exact_virtual_origins() {
        assert!(is_allowed_webview_url(UI_ORIGIN));
        assert!(is_allowed_webview_url(&format!("{UI_ORIGIN}/index.html")));
        assert!(is_allowed_webview_url(&format!(
            "{PREVIEW_ORIGIN}/doc/tok?sheet=0"
        )));

        assert!(!is_allowed_webview_url("https://lumen-ui.invalid.evil.com"));
        assert!(!is_allowed_webview_url("https://example.com"));
        assert!(!is_allowed_webview_url("file:///C:/Windows/win.ini"));
        assert!(!is_allowed_webview_url("javascript:alert(1)"));
    }

    #[test]
    fn placeholder_attrs_and_synthetic_onedrive_refuse_reads() {
        assert!(!is_windows_placeholder_attrs(0));
        assert!(!is_windows_placeholder_attrs(0x20)); // ARCHIVE
        assert!(!is_windows_placeholder_attrs(FILE_ATTRIBUTE_REPARSE_POINT));
        assert!(is_windows_placeholder_attrs(FILE_ATTRIBUTE_OFFLINE));
        assert!(is_windows_placeholder_attrs(FILE_ATTRIBUTE_RECALL_ON_OPEN));
        assert!(is_windows_placeholder_attrs(
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        ));

        let temp = TempDirGuard::new("onedrive-placeholder");
        let onedrive_dir = temp.0.join("OneDrive - Contoso");
        fs::create_dir_all(&onedrive_dir).unwrap();
        let file = onedrive_dir.join("Roadmap.docx");
        fs::write(&file, b"sentinel").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        }

        let mut reg = PreviewResourceRegistry::new();
        let outcome = render_preview_with_synthetic_attrs(
            &file,
            FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            Some(IO_REPARSE_TAG_CLOUD),
            None,
            &mut reg,
            0,
        );
        assert_eq!(
            outcome,
            PreviewOutcome::Placeholder {
                name: "Roadmap.docx".to_string(),
                path: file.display().to_string(),
                provider: "OneDrive".to_string(),
            }
        );

        let junction = classify_preview_eligibility(
            &file,
            FILE_ATTRIBUTE_REPARSE_POINT,
            Some(0xA000_0003),
            false,
            false,
        );
        assert!(matches!(junction, PreviewEligibility::Rejected(_)));

        let hydrated = classify_preview_eligibility(
            &file,
            FILE_ATTRIBUTE_REPARSE_POINT | 0x20,
            Some(0x9000_701A),
            false,
            false,
        );
        assert_eq!(hydrated, PreviewEligibility::Resident);

        let placeholder_html = render_placeholder_html(
            "Roadmap.docx",
            r"C:\Users\alice\OneDrive\Roadmap.docx",
            "OneDrive",
            "deadbeef",
        );
        assert!(placeholder_html.contains("default-src 'none'"));
        assert!(placeholder_html.contains("style-src 'nonce-deadbeef'"));
        assert!(placeholder_html.contains("OneDrive"));
        assert!(placeholder_html.contains("零下载"));
    }

    #[test]
    fn html_sanitizer_strips_xss_remote_fetches_and_rewrites_resident_images() {
        let temp = TempDirGuard::new("html-xss");
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, //
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', //
            0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x10, //
            0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0xF3, 0xFF, 0x61,
        ];
        fs::write(temp.0.join("logo.png"), png_bytes).unwrap();
        let html_file = temp.0.join("report.html");
        fs::write(
            &html_file,
            r#"<!doctype html>
            <html>
              <head>
                <meta http-equiv="refresh" content="0;url=https://evil.invalid">
                <base href="https://evil.invalid/">
                <script>alert("xss1")</script>
                <style>body { background: url(https://evil.invalid/track.png); }</style>
              </head>
              <body onload="alert(2)">
                <h1 onclick="alert(3)">Quarterly Report</h1>
                <iframe src="https://evil.invalid/frame"></iframe>
                <object data="https://evil.invalid/obj"></object>
                <embed src="https://evil.invalid/emb">
                <form action="https://evil.invalid/steal"><input value="secret"></form>
                <a href="javascript:alert(4)">Bad JS</a>
                <a href="&#106;&#97;&#118;&#97;script:alert(5)">Encoded JS</a>
                <a href="https://docs.example.com">External Docs</a>
                <img src="https://tracker.example.com/pixel.gif" alt="Tracker">
                <img src="data:text/html,<script>alert(6)</script>" alt="BadData">
                <img src="logo.png" alt="LocalLogo" onerror="alert(7)">
                <img src="../../outside.png" alt="Traversal">
              </body>
            </html>"#,
        )
        .unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview(&html_file, Some("Quarterly"), &mut reg, 0)
        else {
            panic!("expected ready html preview");
        };
        assert_eq!(
            payload.url,
            format!("{PREVIEW_ORIGIN}/doc/{}", payload.token)
        );
        assert_eq!(payload.match_count, 1);

        let html = doc_html(&reg, &payload);
        let expected_csp = format!(
            "default-src 'none'; img-src {PREVIEW_ORIGIN} data:; style-src 'nonce-{}'; script-src 'nonce-{}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';",
            payload.csp_nonce, payload.csp_nonce
        );
        assert!(html.contains(&expected_csp), "missing strict CSP: {html}");
        assert!(!html.contains("alert(\"xss1\")"));
        assert!(!html.contains("onload="));
        assert!(!html.contains("onclick="));
        assert!(!html.contains("onerror="));
        assert!(!html.contains("javascript:"));
        assert!(!html.contains("<iframe"));
        assert!(!html.contains("<object"));
        assert!(!html.contains("<embed"));
        assert!(!html.contains("<form"));
        assert!(!html.contains("<base"));
        assert!(!html.contains("http-equiv=\"refresh\""));
        assert!(!html.contains("src=\"https://tracker.example.com"));
        assert!(!html.contains("href=\"https://docs.example.com"));
        assert!(html.contains("class=\"lumen-remote-badge\">Tracker</span>"));
        assert!(html.contains(&format!("{PREVIEW_ORIGIN}/res/")));
    }

    #[test]
    fn markdown_renders_features_inert_links_and_local_images() {
        let temp = TempDirGuard::new("markdown");
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, //
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', //
            0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x08, //
            0x08, 0x06, 0x00, 0x00, 0x00, 0xC4, 0x0F, 0xBE, 0x8B,
        ];
        fs::create_dir_all(temp.0.join("assets")).unwrap();
        fs::write(temp.0.join("assets/chart.png"), png_bytes).unwrap();
        let md_path = temp.0.join("notes.md");
        fs::write(
            &md_path,
            "# Architecture\n\n> Local first\n\n- [x] Offline\n- [ ] Cloud\n\n| Col | Val |\n|:---|---:|\n| Foo | 42 |\n\n```rust\nfn hi() {}\n```\n\nSee [Site](https://example.com) and ![Chart](assets/chart.png) and ![Remote](https://evil.com/x.png)\n",
        )
        .unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview(&md_path, Some("Architecture"), &mut reg, 0)
        else {
            panic!("expected ready markdown preview");
        };
        let html = doc_html(&reg, &payload);
        assert!(html.contains("<h1 id=\"architecture\">Architecture</h1>"));
        assert!(html.contains("<blockquote><p>Local first</p>"));
        assert!(html.contains("lumen-task-done"));
        assert!(html.contains("lumen-align-right"));
        assert!(html.contains("<code class=\"language-rust\">fn hi() {}</code>"));
        assert!(html.contains("class=\"lumen-link\" data-lumen-url=\"https://example.com\""));
        assert!(!html.contains("href=\"https://example.com\""));
        assert!(html.contains(&format!("<img src=\"{PREVIEW_ORIGIN}/res/")));
        assert!(html.contains("class=\"lumen-remote-badge\">Remote</span>"));
        assert_eq!(payload.match_count, 1);
    }

    #[test]
    fn docx_renderer_extracts_headings_tables_and_embedded_media() {
        let temp = TempDirGuard::new("docx");
        let docx_path = temp.0.join("spec.docx");
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, //
            0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', //
            0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, //
            0x08, 0x06, 0x00, 0x00, 0x00, 0xA9, 0xF1, 0x9E, 0x7E,
        ];

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file("_rels/.rels", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
                <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
                </Relationships>"#,
            )
            .unwrap();
            zip.start_file("word/_rels/document.xml.rels", opts)
                .unwrap();
            zip.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
                <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/pic1.png"/>
                </Relationships>"#,
            )
            .unwrap();
            zip.start_file("word/document.xml", opts).unwrap();
            zip.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
                <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                  <w:body>
                    <w:p>
                      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                      <w:r><w:t>Design Spec</w:t></w:r>
                    </w:p>
                    <w:p>
                      <w:r><w:rPr><w:b/></w:rPr><w:t>Bold item</w:t></w:r>
                      <w:r><a:blip r:embed="rIdImg1"/></w:r>
                    </w:p>
                    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                  </w:body>
                </w:document>"#,
            )
            .unwrap();
            zip.start_file("word/media/pic1.png", opts).unwrap();
            zip.write_all(png_bytes).unwrap();
            zip.finish().unwrap();
        }
        fs::write(&docx_path, cursor.into_inner()).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview(&docx_path, Some("Design"), &mut reg, 0)
        else {
            panic!("expected ready docx preview");
        };
        let html = doc_html(&reg, &payload);
        assert!(html.contains("<h1>Design Spec</h1>"));
        assert!(html.contains("<strong>Bold item</strong>"));
        assert!(html.contains("<td><p>CellA</p></td>"));
        assert!(html.contains(&format!("{PREVIEW_ORIGIN}/res/")));
        assert_eq!(payload.match_count, 1);
    }

    #[test]
    fn preview_xlsx_via_ffi_links_and_multi_sheet_tabs() {
        assert!(preview_xlsx_via_ffi(&[]).is_none());
        assert!(preview_xlsx_via_ffi(b"not-a-zip").is_none());

        let temp = TempDirGuard::new("xlsx");
        let xlsx_path = temp.0.join("budget.xlsx");
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            for (name, content) in [
                (
                    "xl/workbook.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
                       <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                                 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                         <sheets>
                           <sheet name="Overview" sheetId="1" r:id="rId1"/>
                           <sheet name="Q1" sheetId="2" r:id="rId2"/>
                         </sheets>
                       </workbook>"#,
                ),
                (
                    "xl/_rels/workbook.xml.rels",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
                       <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                         <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
                         <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
                       </Relationships>"#,
                ),
                (
                    "xl/worksheets/sheet1.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
                       <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                         <sheetData>
                           <row r="1">
                             <c r="A1" t="inlineStr"><is><t>Revenue</t></is></c>
                             <c r="B1"><v>128</v></c>
                           </row>
                         </sheetData>
                       </worksheet>"#,
                ),
                (
                    "xl/worksheets/sheet2.xml",
                    r#"<?xml version="1.0" encoding="UTF-8"?>
                       <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                         <sheetData>
                           <row r="1">
                             <c r="A1" t="inlineStr"><is><t>Revenue Target</t></is></c>
                           </row>
                         </sheetData>
                       </worksheet>"#,
                ),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        fs::write(&xlsx_path, cursor.into_inner()).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview(&xlsx_path, Some("Revenue"), &mut reg, 1)
        else {
            panic!("expected ready xlsx preview");
        };
        assert_eq!(payload.sheet_names, vec!["Overview", "Q1"]);
        assert_eq!(payload.active_sheet, 1);
        assert_eq!(payload.match_count, 2);
        assert_eq!(
            sheet_switch_url(&payload.token, 1),
            format!("{PREVIEW_ORIGIN}/doc/{}?sheet=1", payload.token)
        );
        let html = doc_html(&reg, &payload);
        assert!(html.contains("data-sheet-idx=\"1\" data-sheet-name=\"Q1\""));
        assert!(html.contains("lumen-sheet-panel is-active\" data-sheet-idx=\"1\""));
    }

    #[test]
    fn csv_code_and_pdf_renderers_produce_clean_output() {
        let temp = TempDirGuard::new("text-csv-pdf");
        let csv_path = temp.0.join("data.csv");
        fs::write(&csv_path, "Item,Amount\nAlpha,100\nBeta,250.5\n").unwrap();

        let rs_path = temp.0.join("main.rs");
        fs::write(&rs_path, "fn main() {\n    let target = 42;\n}\n").unwrap();

        let pdf_path = temp.0.join("manual.pdf");
        fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n").unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(csv_p) = render_preview(&csv_path, Some("Beta"), &mut reg, 0)
        else {
            panic!("csv");
        };
        assert_eq!(csv_p.match_count, 1);
        assert!(doc_html(&reg, &csv_p).contains("lumen-num\">250.5</td>"));

        let PreviewOutcome::Ready(rs_p) = render_preview(&rs_path, Some("target"), &mut reg, 0)
        else {
            panic!("rs");
        };
        assert_eq!(rs_p.match_count, 1);
        let rs_html = doc_html(&reg, &rs_p);
        assert!(rs_html.contains("lumen-code-line"));
        assert!(rs_html.contains("<mark class=\"lumen-hit lumen-hit-active\">target</mark>"));

        let PreviewOutcome::Ready(pdf_p) = render_preview(&pdf_path, None, &mut reg, 0) else {
            panic!("pdf");
        };
        assert_eq!(pdf_p.format, "pdf");
        assert!(doc_html(&reg, &pdf_p).contains("PDF 1.7"));
    }

    #[test]
    fn image_headers_and_viewport_height_match_aspect_ratio_bounds() {
        let temp = TempDirGuard::new("images");

        // 1920x1080 PNG
        let mut png = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ];
        png.extend_from_slice(&1920u32.to_be_bytes());
        png.extend_from_slice(&1080u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        let png_path = temp.0.join("wide.png");
        fs::write(&png_path, &png).unwrap();

        // 600x900 JPEG SOF0
        let jpeg: Vec<u8> = vec![
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x0B, 0x08, // SOF0, len=11, prec=8
            0x03, 0x84, // height = 900
            0x02, 0x58, // width = 600
            0x03, 0x01, 0x11, 0x00, // components
            0xFF, 0xD9, // EOI
        ];
        let jpg_path = temp.0.join("portrait.jpg");
        fs::write(&jpg_path, &jpeg).unwrap();

        assert_eq!(parse_image_dimensions(&png), Some((1920, 1080)));
        assert_eq!(parse_image_dimensions(&jpeg), Some((600, 900)));

        let h_wide = compute_image_viewport_height(1920, 1080);
        let h_portrait = compute_image_viewport_height(600, 900);
        let h_ultra_wide = compute_image_viewport_height(3000, 200);
        assert!((240..=560).contains(&h_wide));
        assert!((240..=560).contains(&h_portrait));
        assert_eq!(h_ultra_wide, 240);
        assert_eq!(h_portrait, 560);

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(png_p) = render_preview(&png_path, None, &mut reg, 0) else {
            panic!("png");
        };
        assert_eq!(png_p.viewport_height, h_wide);
        let png_html = doc_html(&reg, &png_p);
        assert!(png_html.contains("1920 × 1080 px"));
        let expected_src = format!(
            "src=\"data:image/png;base64,{}\"",
            crate::apps::base64_encode(&png)
        );
        assert!(
            png_html.contains(&expected_src),
            "PNG preview must embed self-contained base64 data URI for sandboxed iframe reliability"
        );
        assert!(png_html.contains(&format!("img-src {PREVIEW_ORIGIN} data:;")));

        let PreviewOutcome::Ready(jpg_p) = render_preview(&jpg_path, None, &mut reg, 0) else {
            panic!("jpg");
        };
        assert_eq!(jpg_p.viewport_height, 560);
        assert!(doc_html(&reg, &jpg_p).contains("600 × 900 px"));
    }

    #[test]
    fn oversize_document_is_rejected_without_panicking() {
        let temp = TempDirGuard::new("oversize");
        let big_txt = temp.0.join("big.txt");
        let data = vec![b'a'; MAX_DOCUMENT_BYTES + 1];
        fs::write(&big_txt, &data).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let outcome = render_preview(&big_txt, None, &mut reg, 0);
        assert!(matches!(outcome, PreviewOutcome::Unavailable { .. }));
    }

    #[test]
    fn additional_image_formats_nonces_and_symlink_refusal_work() {
        let gif = b"GIF89a\x40\x01\xc8\x00\x00\x00\x00";
        assert_eq!(parse_image_dimensions(gif), Some((320, 200)));

        let mut bmp = vec![0u8; 26];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&800i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-600i32).to_le_bytes());
        assert_eq!(parse_image_dimensions(&bmp), Some((800, 600)));

        let mut webp_vp8x = vec![0u8; 30];
        webp_vp8x[0..4].copy_from_slice(b"RIFF");
        webp_vp8x[8..16].copy_from_slice(b"WEBPVP8X");
        webp_vp8x[24..27].copy_from_slice(&[0xFF, 0x03, 0x00]); // 1023 + 1 = 1024
        webp_vp8x[27..30].copy_from_slice(&[0xFF, 0x02, 0x00]); // 767 + 1 = 768
        assert_eq!(parse_image_dimensions(&webp_vp8x), Some((1024, 768)));

        let mut ico = vec![0u8; 22];
        ico[2..4].copy_from_slice(&1u16.to_le_bytes());
        ico[4..6].copy_from_slice(&1u16.to_le_bytes());
        ico[6] = 0; // 256
        ico[7] = 128;
        assert_eq!(parse_image_dimensions(&ico), Some((256, 128)));

        let temp = TempDirGuard::new("symlink-nonce");
        assert!(is_verified_local_directory(&temp.0));

        let real_md = temp.0.join("real.md");
        fs::write(&real_md, "# Hello\n\nWorld\n").unwrap();
        assert!(!is_verified_local_directory(&real_md));

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(first) = render_preview(&real_md, None, &mut reg, 0) else {
            panic!("first md");
        };
        let PreviewOutcome::Ready(second) = render_preview(&real_md, None, &mut reg, 0) else {
            panic!("second md");
        };
        assert_ne!(first.csp_nonce, second.csp_nonce);
        assert_ne!(first.token, second.token);

        #[cfg(unix)]
        {
            let link_md = temp.0.join("link.md");
            std::os::unix::fs::symlink(&real_md, &link_md).unwrap();
            let outcome = render_preview(&link_md, None, &mut reg, 0);
            assert!(matches!(outcome, PreviewOutcome::Unavailable { .. }));
        }
    }

    #[test]
    fn passive_preview_paths_never_hydrate_and_explicit_driver_emits_monotonic_progress() {
        use std::cell::RefCell;
        use std::sync::atomic::AtomicBool;

        let temp = TempDirGuard::new("hydration-driver");
        let cloud_like = temp.0.join("OneDrive").join("deck.pptx");
        fs::create_dir_all(cloud_like.parent().unwrap()).unwrap();
        fs::write(&cloud_like, b"simulated resident bytes").unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let passive = render_preview_with_synthetic_attrs(
            &cloud_like,
            FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            Some(IO_REPARSE_TAG_ONEDRIVE),
            None,
            &mut reg,
            0,
        );
        assert!(matches!(passive, PreviewOutcome::Placeholder { .. }));

        let cancel = AtomicBool::new(false);
        let progress = RefCell::new(Vec::<Option<u8>>::new());
        let chunks = RefCell::new(Vec::<(u64, u64)>::new());
        let outcome = hydrate_with_driver(
            2_500_000,
            1_000_000,
            true,
            &cancel,
            |pct| progress.borrow_mut().push(pct),
            |off, len| {
                chunks.borrow_mut().push((off, len));
                Ok(())
            },
            || Ok(true),
        );
        assert_eq!(outcome, HydrationEvent::Completed);
        assert_eq!(
            *chunks.borrow(),
            vec![(0, 1_000_000), (1_000_000, 1_000_000), (2_000_000, 500_000)]
        );
        let pcts: Vec<u8> = progress.borrow().iter().flatten().copied().collect();
        assert_eq!(pcts.first().copied(), Some(0));
        assert_eq!(pcts.last().copied(), Some(100));
        assert!(pcts.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn hydrate_driver_cancels_midway_and_refuses_symlinks_and_non_resident() {
        use std::cell::RefCell;
        use std::sync::atomic::AtomicBool;

        let cancel = AtomicBool::new(false);
        let progress = RefCell::new(Vec::<Option<u8>>::new());
        let seen_chunks = RefCell::new(0usize);
        let outcome = hydrate_with_driver(
            4_096,
            1_024,
            true,
            &cancel,
            |pct| progress.borrow_mut().push(pct),
            |_, _| {
                let n = {
                    let mut guard = seen_chunks.borrow_mut();
                    *guard += 1;
                    *guard
                };
                if n == 2 {
                    cancel.store(true, Ordering::Relaxed);
                }
                Ok(())
            },
            || Ok(true),
        );
        assert_eq!(outcome, HydrationEvent::Cancelled);
        assert_eq!(*seen_chunks.borrow(), 2);

        let still_placeholder = hydrate_with_driver(
            1_024,
            1_024,
            true,
            &AtomicBool::new(false),
            |_| {},
            |_, _| Ok(()),
            || Ok(false),
        );
        assert!(matches!(still_placeholder, HydrationEvent::Failed(_)));

        let temp = TempDirGuard::new("hydrate-guards");
        assert!(matches!(
            hydrate_cloud_placeholder(&temp.0, &AtomicBool::new(false), |_| {}),
            HydrationEvent::Failed(_)
        ));
        let resident = temp.0.join("local.txt");
        fs::write(&resident, b"hello").unwrap();
        assert_eq!(
            hydrate_cloud_placeholder(&resident, &AtomicBool::new(false), |_| {}),
            HydrationEvent::Completed
        );

        #[cfg(unix)]
        {
            let symlink_path = temp.0.join("sym.txt");
            std::os::unix::fs::symlink(&resident, &symlink_path).unwrap();
            let sym_res = hydrate_cloud_placeholder(&symlink_path, &AtomicBool::new(false), |_| {});
            assert!(matches!(sym_res, HydrationEvent::Failed(_)));
        }
    }

    #[test]
    fn registry_evicts_oldest_when_exceeding_64mib_cap() {
        let mut reg = PreviewResourceRegistry::new();
        let chunk = vec![0xAB_u8; 20 * 1024 * 1024]; // 20 MiB each
        reg.insert(
            "t1".into(),
            "application/octet-stream".into(),
            chunk.clone(),
        );
        reg.insert(
            "t2".into(),
            "application/octet-stream".into(),
            chunk.clone(),
        );
        reg.insert(
            "t3".into(),
            "application/octet-stream".into(),
            chunk.clone(),
        );
        assert_eq!(reg.len(), 3);
        assert_eq!(reg.total_bytes(), 60 * 1024 * 1024);

        // Inserting a 4th 20 MiB entry pushes total to 80 MiB > 64 MiB -> evicts t1.
        reg.insert("t4".into(), "application/octet-stream".into(), chunk);
        assert!(reg.total_bytes() <= MAX_REGISTRY_BYTES);
        assert!(reg.get("t1").is_none());
        assert!(reg.get("t2").is_some());
        assert!(reg.get("t3").is_some());
        assert!(reg.get("t4").is_some());
    }

    #[test]
    fn unsupported_preview_reason_rejects_binary_media_and_archives_without_io() {
        for name in [
            "movie.mp4",
            "archive.zip",
            "ubuntu.iso",
            "setup.exe",
            "deck.pptx",
        ] {
            assert!(
                unsupported_preview_reason(Path::new(name)).is_some(),
                "{name} should be rejected as unsupported"
            );
        }
        for name in [
            "notes.md",
            "report.pdf",
            "spec.docx",
            "budget.xlsx",
            "data.csv",
            "main.rs",
            "photo.png",
            "plain.txt",
            "README",
            ".gitignore",
        ] {
            assert!(
                unsupported_preview_reason(Path::new(name)).is_none(),
                "{name} should be previewable"
            );
        }
    }
}
