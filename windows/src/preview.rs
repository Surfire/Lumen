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
/// Maximum resident PDF byte size loaded into WinRT in-memory stream (`64 MiB`).
pub const MAX_PDF_BYTES: usize = 64 * 1024 * 1024;
/// Maximum resident PDF byte size streamed directly from disk on Windows (`512 MiB`).
#[cfg_attr(not(windows), allow(dead_code))]
pub const MAX_LARGE_PDF_STREAM_BYTES: usize = 512 * 1024 * 1024;
/// Maximum resident media byte size served for QuickLook `<video>` / `<audio>` previews (`64 MiB`).
pub const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;
/// Maximum `.url` / `.webloc` shortcut file byte size (`64 KiB`).
const MAX_LINK_FILE_BYTES: usize = 64 * 1024;
const MAX_FOLDER_PREVIEW_ENTRIES: usize = 40;
const MAX_ZIP_PREVIEW_ENTRIES: usize = 200;
const MAX_PPTX_SLIDES: usize = 200;
const MAX_PPTX_SLIDE_XML: u64 = 2 * 1024 * 1024;
/// Maximum RTF byte size (`16 MiB`).
const MAX_RTF_BYTES: usize = 16 * 1024 * 1024;
/// Maximum SVG byte size (`4 MiB`).
const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_IMAGE_PREVIEW_SIDE: u32 = 1200;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_ENCODED_IMAGE_BYTES: usize = 2 * 1024 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_PDF_RENDER_DIM: u32 = 1600;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_RENDERED_PDF_PNG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PDF_PAGE_CACHE_PAGES: usize = 16;
const MAX_PDF_PAGE_CACHE_BYTES: usize = 24 * 1024 * 1024;
const MAX_RTF_DEPTH: usize = 256;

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
const MAX_DOCX_PREVIEW_HTML_BYTES: usize = 512 * 1024;
const MAX_HIGHLIGHT_MARKS: usize = 200;
const MAX_REGISTRY_ENTRIES: usize = 256;
// 512 KiB headroom above MAX_MEDIA_BYTES (64 MiB) so a max-size media asset and its HTML wrapper coexist.
const MAX_REGISTRY_BYTES: usize = 64 * 1024 * 1024 + 512 * 1024;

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

/// Source backing for lazy per-page PDF rendering in the active preview session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfSourceBacking {
    Bytes(std::sync::Arc<Vec<u8>>),
    ResidentFile(PathBuf),
}

/// Lookup result for a lazy-rendered PDF page request (`PREVIEW_ORIGIN/pdf-page/<token>/<page>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfPageLookup {
    Hit(Vec<u8>),
    Miss(PdfSourceBacking),
    NotFound,
}

#[derive(Clone, Debug)]
struct ActivePdfSession {
    doc_token: String,
    source: PdfSourceBacking,
    total_pages: usize,
    page_cache: HashMap<usize, Vec<u8>>,
    page_cache_order: VecDeque<usize>,
    page_cache_bytes: usize,
}

/// In-memory registry serving token-scoped preview HTML/asset bytes over `PREVIEW_ORIGIN`.
#[derive(Clone, Debug, Default)]
pub struct PreviewResourceRegistry {
    entries: HashMap<String, (String, Vec<u8>)>,
    order: VecDeque<String>,
    total_bytes: usize,
    active_pdf: Option<ActivePdfSession>,
    cleared_active_pdf: bool,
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

    /// Registers (and replaces any prior) active lazy-rendered PDF session.
    pub fn set_active_pdf(
        &mut self,
        doc_token: String,
        source: PdfSourceBacking,
        total_pages: usize,
        initial_pages: Vec<(usize, Vec<u8>)>,
    ) {
        self.active_pdf = Some(ActivePdfSession {
            doc_token: doc_token.clone(),
            source,
            total_pages,
            page_cache: HashMap::new(),
            page_cache_order: VecDeque::new(),
            page_cache_bytes: 0,
        });
        self.cleared_active_pdf = false;
        for (page, png_bytes) in initial_pages {
            self.cache_pdf_page(&doc_token, page, png_bytes);
        }
    }

    /// Drops any active lazy PDF session and cached page PNGs.
    pub fn clear_active_pdf(&mut self) {
        self.active_pdf = None;
        self.cleared_active_pdf = true;
    }

    /// Merges a thread-local staged registry into `self` in insertion order while holding the lock briefly.
    pub fn merge_from(&mut self, mut staged: PreviewResourceRegistry) {
        for token in staged.order.drain(..) {
            if let Some((mime, bytes)) = staged.entries.remove(&token) {
                self.insert(token, mime, bytes);
            }
        }
        if let Some(pdf_session) = staged.active_pdf.take() {
            self.active_pdf = Some(pdf_session);
            self.cleared_active_pdf = false;
        } else if staged.cleared_active_pdf {
            self.active_pdf = None;
            self.cleared_active_pdf = true;
        }
    }

    /// Looks up a rendered page in the active PDF session or returns its backing for off-lock render.
    pub fn lookup_pdf_page_or_source(&self, doc_token: &str, page: usize) -> PdfPageLookup {
        let Some(session) = self.active_pdf.as_ref() else {
            return PdfPageLookup::NotFound;
        };
        if session.doc_token != doc_token || page == 0 || page > session.total_pages {
            return PdfPageLookup::NotFound;
        }
        if let Some(bytes) = session.page_cache.get(&page) {
            return PdfPageLookup::Hit(bytes.clone());
        }
        PdfPageLookup::Miss(session.source.clone())
    }

    /// Stores a newly rasterized page PNG into the active PDF LRU cache if `doc_token` is still current.
    pub fn cache_pdf_page(&mut self, doc_token: &str, page: usize, png_bytes: Vec<u8>) {
        let Some(session) = self.active_pdf.as_mut() else {
            return;
        };
        if session.doc_token != doc_token || page == 0 || page > session.total_pages {
            return;
        }
        if let Some(old) = session.page_cache.remove(&page) {
            session.page_cache_bytes = session.page_cache_bytes.saturating_sub(old.len());
            if let Some(pos) = session
                .page_cache_order
                .iter()
                .position(|existing| *existing == page)
            {
                session.page_cache_order.remove(pos);
            }
        }
        let incoming_len = png_bytes.len();
        if incoming_len > MAX_PDF_PAGE_CACHE_BYTES {
            return;
        }
        while !session.page_cache.is_empty()
            && (session.page_cache.len() >= MAX_PDF_PAGE_CACHE_PAGES
                || session.page_cache_bytes.saturating_add(incoming_len) > MAX_PDF_PAGE_CACHE_BYTES)
        {
            let Some(oldest_page) = session.page_cache_order.pop_front() else {
                break;
            };
            if let Some(evicted) = session.page_cache.remove(&oldest_page) {
                session.page_cache_bytes = session.page_cache_bytes.saturating_sub(evicted.len());
            }
        }
        session.page_cache_bytes = session.page_cache_bytes.saturating_add(incoming_len);
        session.page_cache_order.push_back(page);
        session.page_cache.insert(page, png_bytes);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
        self.active_pdf = None;
        self.cleared_active_pdf = true;
    }
}

/// Parses `pdf-page/<doc_token>/<1-based-page>` subpaths under `PREVIEW_ORIGIN`.
pub fn parse_pdf_page_subpath(subpath: &str) -> Option<(&str, usize)> {
    let rest = subpath.strip_prefix("pdf-page/")?;
    let (doc_token, page_str) = rest.split_once('/')?;
    if doc_token.is_empty()
        || doc_token.len() > 64
        || page_str.contains('/')
        || page_str.is_empty()
        || !doc_token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let page: usize = page_str.parse().ok()?;
    (page > 0).then_some((doc_token, page))
}

/// Rasterizes a single 1-based PDF page from a `PdfSourceBacking` off the registry mutex.
pub fn render_pdf_page_from_backing(source: &PdfSourceBacking, page: usize) -> Option<Vec<u8>> {
    if page == 0 {
        return None;
    }
    #[cfg(windows)]
    {
        let outcome = match source {
            PdfSourceBacking::Bytes(bytes) => win_native::render_pdf_page_png(bytes, page, None),
            PdfSourceBacking::ResidentFile(path) => {
                if is_path_cloud_placeholder_or_disallowed(path) {
                    PdfRenderOutcome::Unavailable
                } else {
                    win_native::render_pdf_file_page_png(path, page, None)
                }
            }
        };
        match outcome {
            PdfRenderOutcome::Rendered { png_bytes, .. } => Some(png_bytes),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (source, page);
        None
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

fn is_zh_locale(locale: &str) -> bool {
    crate::i18n::AppLocale::from_locale_str(locale) == crate::i18n::AppLocale::ZhHans
}

#[inline]
fn l10n<'a>(is_zh: bool, zh: &'a str, en: &'a str) -> &'a str {
    if is_zh { zh } else { en }
}

/// Renders an isolated CSP-protected HTML card for cloud-only placeholder files.
pub fn render_placeholder_html(name: &str, path: &str, provider: &str, nonce: &str) -> String {
    render_placeholder_html_localized(name, path, provider, nonce, "zh-CN")
}

/// Renders a localized isolated CSP-protected HTML card for cloud-only placeholder files.
pub fn render_placeholder_html_localized(
    name: &str,
    path: &str,
    provider: &str,
    nonce: &str,
    locale: &str,
) -> String {
    let html_lang = crate::i18n::AppLocale::from_locale_str(locale).html_lang();
    let pill_suffix = crate::i18n::pick(
        locale,
        "仅云端占位 · 零下载",
        "Cloud Placeholder · Zero Download",
    );
    let desc = crate::i18n::pick(
        locale,
        "此文件当前仅保存在云端，未下载到本地。为避免自动触发流量下载，Lumen 不会读取其内容；按 Enter 可在默认应用中打开并按需同步。",
        "This file is stored in the cloud only and has not been downloaded locally. To avoid automatic downloads, Lumen will not read its contents; press Enter to open it in the default app and sync on demand.",
    );
    let csp = build_csp_meta(nonce, false);
    let css = base_document_css();
    let esc_name = escape_html(name);
    let esc_path = escape_html(path);
    let esc_provider = escape_html(provider);
    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}">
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
      <div class="lumen-placeholder-pill">{esc_provider} · {pill_suffix}</div>
      <h1 class="lumen-placeholder-title">{esc_name}</h1>
      <p class="lumen-placeholder-desc">{desc}</p>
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
    unsupported_preview_reason_localized(path, "en-US")
}

/// Localized variant of [`unsupported_preview_reason`].
pub fn unsupported_preview_reason_localized(path: &Path, locale: &str) -> Option<String> {
    let is_zh = is_zh_locale(locale);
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
        return Some(
            l10n(
                is_zh,
                "暂不支持预览此文件类型",
                "Preview is not supported for this file type",
            )
            .to_string(),
        );
    }
    if is_supported_preview_extension(&ext) {
        return None;
    }
    Some(if is_zh {
        format!("暂不支持预览 .{ext} 文件")
    } else {
        format!("Preview is not supported for .{ext} files")
    })
}

/// Returns `Some(reason)` when `path` is not supported even by the expanded QuickLook renderer
/// (checked passively without opening or hydrating cloud files).
pub fn unsupported_quicklook_preview_reason_localized(path: &Path, locale: &str) -> Option<String> {
    let is_zh = is_zh_locale(locale);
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
        return Some(
            l10n(
                is_zh,
                "暂不支持预览此文件类型",
                "Preview is not supported for this file type",
            )
            .to_string(),
        );
    }
    if is_supported_preview_extension(&ext) || is_quicklook_extra_extension(&ext) {
        return None;
    }
    Some(if is_zh {
        format!("暂不支持预览 .{ext} 文件")
    } else {
        format!("Preview is not supported for .{ext} files")
    })
}

fn is_quicklook_extra_extension(ext: &str) -> bool {
    matches!(
        ext,
        "pptx"
            | "url"
            | "webloc"
            | "zip"
            | "mp4"
            | "m4v"
            | "mov"
            | "webm"
            | "mkv"
            | "mp3"
            | "wav"
            | "m4a"
            | "ogg"
            | "flac"
    )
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
            | "heic"
            | "heif"
            | "rtf"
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
    render_preview_with_options(path, query, registry, sheet_index, 0, "zh-CN", engine)
}

/// Renders a localized, non-hydrating preview package for `path`, supporting explicit PDF `page`
/// selection (`1`-based, or `0` to auto-select matched page / page 1) and `locale`.
pub fn render_preview_with_options(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    render_preview_with_options_cancellable(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine,
        None,
    )
    .unwrap_or_else(|| PreviewOutcome::Unavailable {
        path: path.display().to_string(),
        reason: String::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn render_preview_with_options_cancellable(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    if is_render_cancelled(cancel) {
        return None;
    }
    let path_str = path.display().to_string();
    let title = file_display_name(path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = PreviewFormat::from_extension(&ext);
    let outcome = match format {
        PreviewFormat::Pdf => render_pdf_preview(
            path, &title, &path_str, query, registry, page, locale, engine,
        ),
        PreviewFormat::Image => {
            render_image_preview(path, &title, &path_str, &ext, locale, registry)
        }
        PreviewFormat::Svg => render_svg_preview(path, &title, &path_str, locale, registry),
        PreviewFormat::Rtf => render_rtf_preview(path, &title, &path_str, query, locale, registry),
        PreviewFormat::Docx => {
            return render_docx_preview_cancellable(
                path, &title, &path_str, query, locale, registry, cancel,
            );
        }
        PreviewFormat::Xlsx => render_xlsx_preview(
            path,
            &title,
            &path_str,
            query,
            registry,
            sheet_index,
            locale,
        ),
        PreviewFormat::Delimited => {
            let delimiter = if ext == "tsv" { '\t' } else { ',' };
            render_delimited_preview(
                path, &title, &path_str, &ext, delimiter, query, locale, registry,
            )
        }
        PreviewFormat::Markdown => {
            render_markdown_preview(path, &title, &path_str, query, locale, registry)
        }
        PreviewFormat::Html => {
            render_html_preview(path, &title, &path_str, query, locale, registry)
        }
        PreviewFormat::CodeOrText { is_code } => render_text_preview(
            path, &title, &path_str, &ext, is_code, query, locale, registry,
        ),
    };
    if is_render_cancelled(cancel) {
        return None;
    }
    Some(outcome)
}

#[inline]
fn is_render_cancelled(cancel: Option<(&AtomicU64, u64)>) -> bool {
    cancel.is_some_and(|(gen_atom, expected)| gen_atom.load(Ordering::Acquire) != expected)
}

/// Renders a localized, non-hydrating QuickLook preview package for `path`, supporting folders,
/// `.zip`, `.pptx`, `.url`/`.webloc`, audio/video media, and all standard document/code formats.
pub fn render_quicklook_preview_with_options(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    render_quicklook_preview_with_options_cancellable(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine,
        None,
    )
    .unwrap_or_else(|| PreviewOutcome::Unavailable {
        path: path.display().to_string(),
        reason: String::new(),
    })
}

/// Cancellable variant of [`render_quicklook_preview_with_options`]; returns `None` immediately
/// when `cancel` indicates a newer preview generation has superseded this render.
#[allow(clippy::too_many_arguments)]
pub fn render_quicklook_preview_with_options_cancellable(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    if is_render_cancelled(cancel) {
        return None;
    }
    let path_str = path.display().to_string();
    let title = file_display_name(path);
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Some(render_folder_preview(
            path, &title, &path_str, query, locale, registry,
        ));
    }
    if let Some(reason) = unsupported_quicklook_preview_reason_localized(path, locale) {
        return Some(PreviewOutcome::Unavailable {
            path: path_str,
            reason,
        });
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let outcome = match ext.as_str() {
        "pptx" => render_pptx_preview(path, &title, &path_str, query, locale, registry),
        "url" | "webloc" => {
            render_link_preview(path, &title, &path_str, &ext, query, locale, registry)
        }
        "zip" => render_zip_preview(path, &title, &path_str, query, locale, registry),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "mp3" | "wav" | "m4a" | "ogg" | "flac" => {
            render_media_preview(path, &title, &path_str, &ext, locale, registry)
        }
        _ => {
            return render_preview_with_options_cancellable(
                path,
                query,
                registry,
                sheet_index,
                page,
                locale,
                engine,
                cancel,
            );
        }
    };
    if is_render_cancelled(cancel) {
        return None;
    }
    Some(outcome)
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
    Svg,
    Rtf,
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
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "heic" | "heif" => {
                Self::Image
            }
            "svg" => Self::Svg,
            "rtf" => Self::Rtf,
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

fn localize_resident_reason(reason: String, is_zh: bool) -> String {
    if !is_zh {
        return reason;
    }
    if reason == "Symlink targets are not previewed" {
        return "不支持预览符号链接目标".to_string();
    }
    if reason == "Target is not a regular file" {
        return "目标不是常规文件".to_string();
    }
    if reason == "File changed or exceeded preview limit" {
        return "文件在读取期间发生变更或超出预览大小限制".to_string();
    }
    if reason == "Reparse point or junction is not a resident local file" {
        return "重解析点或目录联接不是本地常驻文件".to_string();
    }
    if reason == "Directories cannot be previewed" {
        return "不支持预览文件夹".to_string();
    }
    if reason == "Cannot access file" {
        return "无法访问文件".to_string();
    }
    if reason == "Unsupported or oversized file" {
        return "不支持的文件类型或文件过大".to_string();
    }
    if let Some(rest) = reason.strip_prefix("Cannot access file: ") {
        return format!("无法访问文件: {rest}");
    }
    if let Some(rest) = reason.strip_prefix("Failed to open file: ") {
        return format!("打开文件失败: {rest}");
    }
    if let Some(rest) = reason.strip_prefix("Failed to stat file: ") {
        return format!("读取文件属性失败: {rest}");
    }
    if let Some(rest) = reason.strip_prefix("Failed to read file: ") {
        return format!("读取文件内容失败: {rest}");
    }
    if let Some(rest) = reason.strip_prefix("Failed to read header: ") {
        return format!("读取文件头失败: {rest}");
    }
    if let Some(rest) = reason.strip_prefix("Could not disable cloud recall: ") {
        return format!("无法启用零下载防护策略: {rest}");
    }
    if let Some(mid) = reason
        .strip_prefix("File exceeds ")
        .and_then(|s| s.strip_suffix(" MiB preview limit"))
    {
        return format!("文件超过 {mid} MiB 预览大小限制");
    }
    reason
}

fn read_bytes_or_outcome(
    path: &Path,
    path_str: &str,
    max_bytes: usize,
    is_zh: bool,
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
            reason: localize_resident_reason(reason, is_zh),
        })),
    }
}

// MARK: - Format Renderers

#[allow(clippy::too_many_arguments)]
fn render_text_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    is_code: bool,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "二进制或非 UTF-8 文件，无法作为文本预览",
                "Binary or non-UTF-8 file cannot be previewed as text",
            )
            .to_string(),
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
    let line_unit = l10n(is_zh, "行", "lines");
    let header_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {} {}</span></div>",
        escape_html(title),
        escape_html(&badge),
        lines.len(),
        line_unit
    );

    let body_html = if is_code {
        let style = comment_style_for_ext(ext);
        let is_rust = ext == "rs";
        let mut in_block_comment = false;
        let mut out = String::with_capacity(normalized.len() + lines.len() * 64);
        out.push_str(&header_html);
        out.push_str("<pre class=\"lumen-code-view\"><code>");
        for line in &lines {
            out.push_str("<span class=\"lumen-code-line\">");
            out.push_str(&highlight_code_line_to_html(
                line,
                style,
                is_rust,
                &mut in_block_comment,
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
        0,
        0,
        460,
        locale,
        registry,
    )
}

fn render_markdown_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "Markdown 文件不是有效的 UTF-8 编码",
                "Markdown file is not valid UTF-8",
            )
            .to_string(),
        };
    };

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut ctx = MarkdownContext::new(base_dir, is_zh, registry);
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
        0,
        0,
        460,
        locale,
        registry,
    )
}

fn render_html_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_html) = decode_html_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "HTML 文档为空或无法解码",
                "Empty or undecodable HTML document",
            )
            .to_string(),
        };
    };

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut resolver = LocalSiblingImageResolver::new(base_dir, registry);
    let sanitized =
        HTMLSanitizer::sanitize(&raw_html, is_zh, &mut |raw_src| resolver.resolve(raw_src));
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
        0,
        0,
        460,
        locale,
        registry,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_delimited_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    delimiter: char,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_DOCUMENT_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(text) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "表格文本文件不是有效的 UTF-8 编码",
                "Delimited file is not valid UTF-8",
            )
            .to_string(),
        };
    };
    let (rows, truncated) =
        parse_delimited(&text, delimiter, MAX_DELIMITED_ROWS, MAX_DELIMITED_COLS);
    if rows.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "表格文件为空，没有可显示的行",
                "Delimited file has no rows",
            )
            .to_string(),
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
        let note = if is_zh {
            format!("预览已截断（最多显示 {MAX_DELIMITED_ROWS} 行 / {MAX_DELIMITED_COLS} 列）。")
        } else {
            format!(
                "Preview truncated at {MAX_DELIMITED_ROWS} rows / {MAX_DELIMITED_COLS} columns."
            )
        };
        html.push_str(&format!("<div class=\"lumen-truncated-note\">{note}</div>"));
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
        0,
        0,
        480,
        locale,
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
    locale: &str,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_json) = preview_xlsx_via_ffi(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "无法解析 .xlsx 工作簿",
                "Could not decode .xlsx workbook",
            )
            .to_string(),
        };
    };
    let Ok(decoded) = serde_json::from_str::<XlsxPayloadJson>(&raw_json) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                ".xlsx 预览数据格式无效",
                "Invalid .xlsx preview payload",
            )
            .to_string(),
        };
    };
    if decoded.sheets.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "工作簿不包含任何工作表",
                "Workbook contains no worksheets",
            )
            .to_string(),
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

    let empty_sheet_label = l10n(is_zh, "空白工作表", "Empty sheet");
    let truncated_note = l10n(
        is_zh,
        "大型工作簿预览已截断，以保持即时渲染响应。",
        "Large workbook preview truncated to keep rendering instant.",
    );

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
            html.push_str(&format!(
                "<div class=\"lumen-sheet-empty\">{empty_sheet_label}</div>"
            ));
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
            html.push_str(&format!(
                "<div class=\"lumen-truncated-note\">{truncated_note}</div>"
            ));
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
        0,
        0,
        500,
        locale,
        registry,
    )
}

fn render_docx_preview_cancellable(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    if is_render_cancelled(cancel) {
        return None;
    }
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return Some(*outcome),
    };
    if is_render_cancelled(cancel) {
        return None;
    }

    let body_inner = match extract_docx_html_cancellable(&bytes, is_zh, registry, cancel) {
        Ok(html) if !html.trim().is_empty() => html,
        Ok(_) => {
            return Some(PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "DOCX 文档没有可显示的文本内容",
                    "DOCX document has no visible content",
                )
                .to_string(),
            });
        }
        Err(err) if err == "__cancelled__" => return None,
        Err(err) => {
            return Some(PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法解析 .docx 文档: {err}")
                } else {
                    format!("Could not decode .docx archive: {err}")
                },
            });
        }
    };
    if is_render_cancelled(cancel) {
        return None;
    }

    let wrapped_body = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">{body_inner}</div></div>"
    );
    let needles = extract_query_needles(query);
    let match_count = count_html_text_matches(&wrapped_body, &needles);

    Some(wrap_and_register(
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
        0,
        0,
        500,
        locale,
        registry,
    ))
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum PdfRenderOutcome {
    Rendered {
        png_bytes: Vec<u8>,
        width: u32,
        height: u32,
        current_page: usize,
        total_pages: usize,
    },
    PasswordProtected,
    Unavailable,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum PdfInitOutcome {
    Ready {
        total_pages: usize,
        target_page: usize,
        page_sizes: Vec<(u32, u32)>,
        preloaded_pages: Vec<(usize, Vec<u8>)>,
    },
    PasswordProtected,
    TooLarge,
    Unavailable,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn resolve_pdf_target_page(
    requested_page: usize,
    matched_page: Option<usize>,
    total_pages: usize,
) -> usize {
    if total_pages == 0 {
        return 0;
    }
    let raw = if requested_page > 0 {
        requested_page
    } else {
        matched_page.unwrap_or(1)
    };
    raw.clamp(1, total_pages)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn compute_scaled_dimensions(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    if width == 0 || height == 0 || max_side == 0 {
        return (max_side.max(1), max_side.max(1));
    }
    if width <= max_side && height <= max_side {
        return (width, height);
    }
    if width >= height {
        let scaled_h =
            (u64::from(height) * u64::from(max_side) + u64::from(width) / 2) / u64::from(width);
        (max_side, scaled_h.clamp(1, u64::from(max_side)) as u32)
    } else {
        let scaled_w =
            (u64::from(width) * u64::from(max_side) + u64::from(height) / 2) / u64::from(height);
        (scaled_w.clamp(1, u64::from(max_side)) as u32, max_side)
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn compute_pdf_render_dimensions(width: f32, height: f32, max_side: u32) -> (u32, u32) {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 || max_side == 0 {
        return (850.min(max_side.max(1)), 1100.min(max_side.max(1)));
    }
    let wf = f64::from(width);
    let hf = f64::from(height);
    let long = wf.max(hf);
    let target_long = if long > f64::from(max_side) {
        f64::from(max_side)
    } else {
        (long * 1.5).min(f64::from(max_side))
    };
    let scale = target_long / long;
    let out_w = (wf * scale).round().clamp(1.0, f64::from(max_side)) as u32;
    let out_h = (hf * scale).round().clamp(1.0, f64::from(max_side)) as u32;
    (out_w, out_h)
}

pub(crate) fn build_continuous_pdf_markup(
    doc_token: &str,
    title: &str,
    page_sizes: &[(u32, u32)],
    target_page: usize,
    preloaded_page_nums: &[usize],
    excerpt_html: &str,
    is_zh: bool,
) -> (String, String, i32) {
    let total_pages = page_sizes.len();
    let clamped_target = target_page.clamp(1, total_pages.max(1));
    let preloaded_set: HashSet<usize> = preloaded_page_nums.iter().copied().collect();
    let (p1_w, p1_h) = page_sizes.first().copied().unwrap_or((850, 1100));
    let mut extra_css = format!(
        ".lumen-pdf-page-surface {{ aspect-ratio: {} / {}; }}\n",
        p1_w.max(1),
        p1_h.max(1)
    );

    let mut pages_html = String::with_capacity(total_pages.saturating_mul(220));
    for (idx, &(pw, ph)) in page_sizes.iter().enumerate() {
        let page_num = idx + 1;
        let w = pw.max(1);
        let h = ph.max(1);
        if (w, h) != (p1_w.max(1), p1_h.max(1)) {
            extra_css.push_str(&format!(
                ".lumen-pdf-page-card[data-page=\"{page_num}\"] .lumen-pdf-page-surface {{ aspect-ratio: {w} / {h}; }}\n"
            ));
        }
        let page_url = format!("{PREVIEW_ORIGIN}/pdf-page/{doc_token}/{page_num}");
        let escaped_url = escape_html(&page_url);
        let alt_text = escape_html(&format!("{title} - {page_num}"));
        let is_preloaded = preloaded_set.contains(&page_num);
        let surface_cls = if is_preloaded {
            "lumen-pdf-page-surface"
        } else {
            "lumen-pdf-page-surface is-loading"
        };
        let img_tag = if is_preloaded {
            format!(
                "<img class=\"lumen-pdf-page-img\" src=\"{escaped_url}\" data-src=\"{escaped_url}\" alt=\"{alt_text}\" decoding=\"async\">"
            )
        } else {
            format!(
                "<img class=\"lumen-pdf-page-img is-pending\" data-src=\"{escaped_url}\" alt=\"{alt_text}\" decoding=\"async\">"
            )
        };
        pages_html.push_str(&format!(
            "<section class=\"lumen-pdf-page-card\" data-page=\"{page_num}\">\
             <div class=\"{surface_cls}\">{img_tag}</div>\
             <div class=\"lumen-pdf-page-footer\">{page_num} / {total_pages}</div>\
             </section>"
        ));
    }

    let zh_attr = if is_zh { "1" } else { "0" };
    let body_html = format!(
        "<div id=\"lumen-pdf-stream\" class=\"lumen-pdf-stream\" data-total=\"{total_pages}\" data-initial-page=\"{clamped_target}\" data-zh=\"{zh_attr}\">\
         {excerpt_html}\
         {pages_html}\
         </div>"
    );

    let viewport_height = if total_pages <= 1 && p1_w > p1_h {
        compute_image_viewport_height(p1_w, p1_h).max(520)
    } else {
        680
    };

    (body_html, extra_css, viewport_height)
}

#[allow(clippy::too_many_arguments)]
fn render_pdf_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    registry.clear_active_pdf();
    let is_zh = is_zh_locale(locale);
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
                reason: localize_resident_reason(reason, is_zh),
            };
        }
    };

    let pdf_version = parse_pdf_version(&header);
    let excerpt = match engine {
        Some(eng) => eng.excerpt(path_str, query, None, 1800),
        None => lookup_pdf_excerpt(path_str, query),
    };
    let matched_page: Option<usize> = if page == 0 {
        engine.and_then(|eng| eng.pdf_matched_page(path_str, query))
    } else {
        None
    };

    #[cfg(windows)]
    let (init_outcome, source_backing): (PdfInitOutcome, Option<PdfSourceBacking>) = if total_len
        <= MAX_PDF_BYTES as u64
    {
        match read_resident_bounded(path, MAX_PDF_BYTES) {
            ResidentRead::Bytes(pdf_bytes) => {
                let arc_bytes = std::sync::Arc::new(pdf_bytes);
                let init = win_native::inspect_pdf_bytes_and_render_initial(
                    &arc_bytes,
                    page,
                    matched_page,
                );
                (init, Some(PdfSourceBacking::Bytes(arc_bytes)))
            }
            ResidentRead::Placeholder { name, provider } => {
                return PreviewOutcome::Placeholder {
                    name,
                    path: path_str.to_string(),
                    provider,
                };
            }
            ResidentRead::Header { .. } | ResidentRead::Unavailable(_) => {
                (PdfInitOutcome::Unavailable, None)
            }
        }
    } else if total_len <= MAX_LARGE_PDF_STREAM_BYTES as u64 {
        if is_path_cloud_placeholder_or_disallowed(path) {
            (PdfInitOutcome::Unavailable, None)
        } else {
            let init = win_native::inspect_pdf_file_and_render_initial(path, page, matched_page);
            (
                init,
                Some(PdfSourceBacking::ResidentFile(path.to_path_buf())),
            )
        }
    } else {
        (PdfInitOutcome::TooLarge, None)
    };

    #[cfg(not(windows))]
    let (init_outcome, source_backing): (PdfInitOutcome, Option<PdfSourceBacking>) = {
        let _ = (page, matched_page);
        (PdfInitOutcome::Unavailable, None)
    };

    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;

    if let PdfInitOutcome::Ready {
        total_pages,
        target_page,
        page_sizes,
        preloaded_pages,
    } = init_outcome
    {
        let doc_token = format!("pdf-{}", generate_random_hex(12));
        let preloaded_nums: Vec<usize> = preloaded_pages.iter().map(|(p, _)| *p).collect();
        if let Some(backing) = source_backing {
            registry.set_active_pdf(doc_token.clone(), backing, total_pages, preloaded_pages);
        }
        let excerpt_html = if !needles.is_empty()
            && let Some(text) = excerpt.as_deref()
        {
            let highlighted =
                highlight_text_to_html(text, &needles, &mut match_count, &mut active_set);
            let summary_label = l10n(is_zh, "匹配摘要", "Matched Excerpt");
            format!(
                "<details class=\"lumen-pdf-excerpt-box lumen-pdf-excerpt-box--canvas\"><summary>{summary_label}</summary><div class=\"lumen-pdf-excerpt\">{highlighted}</div></details>"
            )
        } else {
            String::new()
        };
        let (body_html, extra_css, viewport_height) = build_continuous_pdf_markup(
            &doc_token,
            title,
            &page_sizes,
            target_page,
            &preloaded_nums,
            &excerpt_html,
            is_zh,
        );
        return wrap_and_register(
            path_str,
            title,
            "pdf",
            &body_html,
            "lumen-mode-pdf",
            &extra_css,
            query,
            Some(match_count),
            Vec::new(),
            0,
            total_pages,
            target_page,
            viewport_height,
            locale,
            registry,
        );
    }

    let (password_locked, too_large) = match init_outcome {
        PdfInitOutcome::PasswordProtected => (true, false),
        PdfInitOutcome::TooLarge => (false, true),
        PdfInitOutcome::Unavailable | PdfInitOutcome::Ready { .. } => (false, false),
    };

    let size_label = format_byte_size(total_len);
    let version_badge = pdf_version
        .as_deref()
        .map(|v| format!("PDF {v}"))
        .unwrap_or_else(|| "PDF".to_string());

    let excerpt_html = if let Some(text) = excerpt.as_deref() {
        let highlighted = highlight_text_to_html(text, &needles, &mut match_count, &mut active_set);
        format!("<div class=\"lumen-pdf-excerpt\">{highlighted}</div>")
    } else {
        let note = if password_locked {
            l10n(
                is_zh,
                "此 PDF 受密码保护，无法渲染页面内容。可按 Enter 使用系统默认 PDF 阅读器打开。",
                "This PDF is password-protected and cannot be rendered inline. Press Enter to open it in your default PDF viewer.",
            )
        } else if too_large {
            l10n(
                is_zh,
                "此 PDF 文件超过 512 MB 预览上限，无法渲染页面内容。可按 Enter 使用系统默认 PDF 阅读器打开。",
                "This PDF exceeds the 512 MB preview limit and cannot be rendered inline. Press Enter to open it in your default PDF viewer.",
            )
        } else {
            l10n(
                is_zh,
                "此 PDF 尚未提取正文摘要或不包含可索引文本层。可按 Enter 使用系统默认 PDF 阅读器查看完整页面。",
                "No indexed text excerpt is available for this PDF. Press Enter to open it in your default PDF viewer.",
            )
        };
        format!("<div class=\"lumen-pdf-empty\">{note}</div>")
    };

    let password_banner = if password_locked && excerpt.is_some() {
        let note = l10n(
            is_zh,
            "此 PDF 受密码保护，无法渲染页面图像，以下仅展示已索引文本摘要。",
            "This PDF is password-protected; page rendering is unavailable, showing indexed excerpt below.",
        );
        format!("<div class=\"lumen-pdf-empty\">{note}</div>")
    } else {
        String::new()
    };

    let body_html = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">\
        <div class=\"lumen-pdf-header\"><div class=\"lumen-pdf-badges\"><span class=\"lumen-remote-badge\">{version_badge}</span></div>\
        <span class=\"lumen-file-meta\">{size_label}</span></div>\
        <h2 class=\"lumen-pdf-title\">{}</h2>\
        {password_banner}\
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
        0,
        0,
        460,
        locale,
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
    let db_path = crate::paths::database_path();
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
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_IMAGE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(mime) = sniff_raster_image_mime(&bytes, Some(ext)) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "不支持或已损坏的图片文件",
                "Unsupported or corrupted image file",
            )
            .to_string(),
        };
    };

    #[cfg(windows)]
    let prepared: Option<(u32, u32, &'static str, Vec<u8>)> =
        match win_native::process_image_with_wic(&bytes, mime) {
            Some(res) => Some(res),
            None => {
                // Header-only synthetic images or web-native formats <= 2 MiB fall back cleanly.
                if bytes.len() <= MAX_ENCODED_IMAGE_BYTES
                    && !matches!(mime, "image/heic" | "image/heif")
                {
                    parse_image_dimensions(&bytes).map(|(w, h)| (w, h, mime, bytes))
                } else {
                    None
                }
            }
        };

    #[cfg(not(windows))]
    let prepared: Option<(u32, u32, &'static str, Vec<u8>)> =
        parse_image_dimensions(&bytes).map(|(w, h)| (w, h, mime, bytes));

    let Some((width, height, out_mime, out_bytes)) = prepared else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "无法解析图片尺寸或解码图像",
                "Could not decode image dimensions",
            )
            .to_string(),
        };
    };

    let img_token = format!("img-{}", generate_random_hex(12));
    registry.insert(img_token.clone(), out_mime.to_string(), out_bytes);
    let img_src = format!("{PREVIEW_ORIGIN}/preview/{img_token}");
    let viewport_height = compute_image_viewport_height(width, height);

    let body_html = format!(
        "<div class=\"lumen-image-stage\">\
        <img class=\"lumen-image-fit\" src=\"{}\" alt=\"{}\">\
        <div class=\"lumen-image-meta\">{} × {} px</div>\
        </div>",
        escape_html(&img_src),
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
        0,
        0,
        viewport_height,
        locale,
        registry,
    )
}

fn render_svg_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_SVG_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    let Some(raw_svg) = decode_utf8_text(&bytes) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "SVG 文件不是有效的 UTF-8 编码",
                "SVG file is not valid UTF-8",
            )
            .to_string(),
        };
    };
    let Some((sanitized_svg, dims)) = sanitize_svg_with_dims(&raw_svg) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "SVG 文档无效或无法安全净化",
                "SVG document is invalid or could not be sanitized",
            )
            .to_string(),
        };
    };

    let img_token = format!("img-{}", generate_random_hex(12));
    registry.insert(
        img_token.clone(),
        "image/svg+xml; charset=utf-8".to_string(),
        sanitized_svg.into_bytes(),
    );
    let img_src = format!("{PREVIEW_ORIGIN}/preview/{img_token}");
    let (viewport_height, meta_label) = match dims {
        Some((w, h)) => (
            compute_image_viewport_height(w, h),
            format!("SVG · {w} × {h}"),
        ),
        None => (420, "SVG".to_string()),
    };

    let body_html = format!(
        "<div class=\"lumen-image-stage\">\
        <img class=\"lumen-image-fit\" src=\"{}\" alt=\"{}\">\
        <div class=\"lumen-image-meta\">{meta_label}</div>\
        </div>",
        escape_html(&img_src),
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "svg",
        &body_html,
        "lumen-mode-image",
        "",
        None,
        Some(0),
        Vec::new(),
        0,
        0,
        0,
        viewport_height,
        locale,
        registry,
    )
}

fn render_rtf_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_RTF_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let text = match extract_rtf_text(&bytes) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "RTF 文档没有可显示的文本内容",
                    "RTF document has no visible content",
                )
                .to_string(),
            };
        }
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法解析 .rtf 文档: {err}")
                } else {
                    format!("Could not decode .rtf document: {err}")
                },
            };
        }
    };

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let line_count = normalized.lines().count().max(1);
    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;
    let highlighted =
        highlight_text_to_html(&normalized, &needles, &mut match_count, &mut active_set);
    let line_unit = l10n(is_zh, "行", "lines");
    let body_html = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">\
        <div class=\"lumen-pdf-header\"><span class=\"lumen-remote-badge\">RTF</span>\
        <span class=\"lumen-file-meta\">{line_count} {line_unit}</span></div>\
        <h2 class=\"lumen-pdf-title\">{}</h2>\
        <div class=\"lumen-rtf-body\">{highlighted}</div>\
        </div></div>",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "rtf",
        &body_html,
        "lumen-mode-word",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        480,
        locale,
        registry,
    )
}

// MARK: - QuickLook Extended Renderers (Syntax, PPTX, Links, Folder, ZIP, Media)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SyntaxKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommentStyle {
    SlashAndBlock,
    Hash,
    DoubleDash,
    Semicolon,
    None,
}

fn comment_style_for_ext(ext: &str) -> CommentStyle {
    match ext {
        "rs" | "swift" | "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "c" | "h" | "cc" | "cpp"
        | "cxx" | "hpp" | "go" | "java" | "kt" | "kts" | "cs" | "php" | "css" | "scss" | "less"
        | "jsonc" | "scala" | "groovy" | "dart" | "zig" | "proto" => CommentStyle::SlashAndBlock,
        "py" | "sh" | "bash" | "zsh" | "rb" | "pl" | "pm" | "r" | "yaml" | "yml" | "toml"
        | "ini" | "cfg" | "conf" | "ps1" | "nix" | "tf" | "tfvars" | "hcl" | "jl" | "nim"
        | "cmake" | "gitignore" | "dockerignore" | "editorconfig" | "env" | "properties" => {
            CommentStyle::Hash
        }
        "sql" | "lua" | "hs" | "elm" => CommentStyle::DoubleDash,
        "clj" | "cljs" | "asm" => CommentStyle::Semicolon,
        _ => CommentStyle::None,
    }
}

fn is_syntax_keyword(word: &str) -> bool {
    matches!(
        word,
        "fn" | "let"
            | "mut"
            | "const"
            | "pub"
            | "struct"
            | "enum"
            | "impl"
            | "trait"
            | "for"
            | "in"
            | "while"
            | "loop"
            | "if"
            | "else"
            | "elif"
            | "match"
            | "return"
            | "break"
            | "continue"
            | "async"
            | "await"
            | "use"
            | "mod"
            | "crate"
            | "self"
            | "Self"
            | "super"
            | "type"
            | "where"
            | "unsafe"
            | "extern"
            | "function"
            | "var"
            | "class"
            | "interface"
            | "export"
            | "import"
            | "from"
            | "default"
            | "switch"
            | "case"
            | "try"
            | "catch"
            | "finally"
            | "throw"
            | "new"
            | "def"
            | "except"
            | "raise"
            | "with"
            | "as"
            | "pass"
            | "yield"
            | "lambda"
            | "None"
            | "True"
            | "False"
            | "true"
            | "false"
            | "null"
            | "nil"
            | "undefined"
            | "func"
            | "package"
            | "defer"
            | "go"
            | "chan"
            | "select"
            | "guard"
            | "protocol"
            | "extension"
            | "private"
            | "public"
            | "internal"
            | "static"
            | "final"
            | "void"
            | "bool"
            | "SELECT"
            | "FROM"
            | "WHERE"
            | "INSERT"
            | "UPDATE"
            | "DELETE"
            | "JOIN"
            | "CREATE"
            | "TABLE"
            | "AND"
            | "OR"
            | "NOT"
            | "NULL"
    )
}

fn push_syntax_token(
    tokens: &mut Vec<(usize, usize, SyntaxKind)>,
    start: usize,
    end: usize,
    kind: SyntaxKind,
) {
    if start >= end {
        return;
    }
    if kind == SyntaxKind::Plain
        && let Some(last) = tokens.last_mut()
        && last.2 == SyntaxKind::Plain
        && last.1 == start
    {
        last.1 = end;
        return;
    }
    tokens.push((start, end, kind));
}

fn scan_quoted_string(line: &str, start: usize, quote: u8) -> usize {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 1;
            if i < bytes.len() {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
            }
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
    }
    bytes.len()
}

fn rust_char_literal_end(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start + 1;
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'\\' {
        i += 1;
        if i >= bytes.len() {
            return None;
        }
        i += line[i..].chars().next().map_or(1, char::len_utf8);
        while i < bytes.len() && i - start <= 12 {
            if bytes[i] == b'\'' {
                return Some(i + 1);
            }
            if bytes[i].is_ascii_whitespace() {
                return None;
            }
            i += line[i..].chars().next().map_or(1, char::len_utf8);
        }
        None
    } else {
        let ch_len = line[i..].chars().next()?.len_utf8();
        let after = i + ch_len;
        (bytes.get(after) == Some(&b'\'')).then_some(after + 1)
    }
}

fn tokenize_code_line(
    line: &str,
    style: CommentStyle,
    is_rust: bool,
    in_block_comment: &mut bool,
) -> Vec<(usize, usize, SyntaxKind)> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0usize;

    while i < bytes.len() {
        if *in_block_comment {
            if let Some(rel) = line[i..].find("*/") {
                let end = i + rel + 2;
                push_syntax_token(&mut tokens, i, end, SyntaxKind::Comment);
                *in_block_comment = false;
                i = end;
                continue;
            }
            push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
            break;
        }

        if style == CommentStyle::SlashAndBlock {
            if line[i..].starts_with("//") {
                push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
                break;
            }
            if line[i..].starts_with("/*") {
                if let Some(rel) = line[i + 2..].find("*/") {
                    let end = i + 2 + rel + 2;
                    push_syntax_token(&mut tokens, i, end, SyntaxKind::Comment);
                    i = end;
                } else {
                    push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
                    *in_block_comment = true;
                    break;
                }
                continue;
            }
        } else if (style == CommentStyle::Hash && bytes[i] == b'#')
            || (style == CommentStyle::DoubleDash && line[i..].starts_with("--"))
            || (style == CommentStyle::Semicolon && bytes[i] == b';')
        {
            push_syntax_token(&mut tokens, i, bytes.len(), SyntaxKind::Comment);
            break;
        }

        if bytes[i] == b'"' || bytes[i] == b'`' {
            let end = scan_quoted_string(line, i, bytes[i]);
            push_syntax_token(&mut tokens, i, end, SyntaxKind::String);
            i = end;
            continue;
        }

        if bytes[i] == b'\'' {
            if is_rust {
                if let Some(end) = rust_char_literal_end(line, i) {
                    push_syntax_token(&mut tokens, i, end, SyntaxKind::String);
                    i = end;
                    continue;
                }
            } else {
                let end = scan_quoted_string(line, i, b'\'');
                push_syntax_token(&mut tokens, i, end, SyntaxKind::String);
                i = end;
                continue;
            }
        }

        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && bytes[i].is_ascii_digit() {
            let mut end = i + 1;
            if bytes[i] == b'0'
                && matches!(
                    bytes.get(end),
                    Some(b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
                )
            {
                end += 1;
                while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b'_') {
                    end += 1;
                }
            } else {
                while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                    end += 1;
                }
                if bytes.get(end) == Some(&b'.')
                    && bytes.get(end + 1).is_some_and(u8::is_ascii_digit)
                {
                    end += 1;
                    while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'_') {
                        end += 1;
                    }
                }
                if matches!(bytes.get(end), Some(b'e' | b'E')) {
                    let mut exp = end + 1;
                    if matches!(bytes.get(exp), Some(b'+' | b'-')) {
                        exp += 1;
                    }
                    if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                        end = exp;
                        while end < bytes.len()
                            && (bytes[end].is_ascii_digit() || bytes[end] == b'_')
                        {
                            end += 1;
                        }
                    }
                }
            }
            push_syntax_token(&mut tokens, i, end, SyntaxKind::Number);
            i = end;
            continue;
        }

        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let mut end = i + 1;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            let kind = if is_syntax_keyword(&line[i..end]) {
                SyntaxKind::Keyword
            } else {
                SyntaxKind::Plain
            };
            push_syntax_token(&mut tokens, i, end, kind);
            i = end;
            continue;
        }

        let step = line[i..].chars().next().map_or(1, char::len_utf8);
        push_syntax_token(&mut tokens, i, i + step, SyntaxKind::Plain);
        i += step;
    }

    tokens
}

fn find_highlight_ranges(
    text: &str,
    needles: &[String],
    remaining_marks: usize,
) -> Vec<(usize, usize)> {
    if needles.is_empty() || remaining_marks == 0 {
        return Vec::new();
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
    ranges.sort_by_key(|r| r.0);
    if ranges.len() > remaining_marks {
        ranges.truncate(remaining_marks);
    }
    ranges
}

fn emit_syntax_tokens_slice(
    out: &mut String,
    line: &str,
    slice_start: usize,
    slice_end: usize,
    tokens: &[(usize, usize, SyntaxKind)],
) {
    if slice_start >= slice_end {
        return;
    }
    for &(tok_s, tok_e, kind) in tokens {
        if tok_e <= slice_start {
            continue;
        }
        if tok_s >= slice_end {
            break;
        }
        let s = tok_s.max(slice_start);
        let e = tok_e.min(slice_end);
        if s >= e {
            continue;
        }
        let escaped = escape_html(&line[s..e]);
        match kind {
            SyntaxKind::Plain => out.push_str(&escaped),
            SyntaxKind::Keyword => {
                out.push_str("<span class=\"lumen-tok-kw\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
            SyntaxKind::String => {
                out.push_str("<span class=\"lumen-tok-str\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
            SyntaxKind::Comment => {
                out.push_str("<span class=\"lumen-tok-cmt\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
            SyntaxKind::Number => {
                out.push_str("<span class=\"lumen-tok-num\">");
                out.push_str(&escaped);
                out.push_str("</span>");
            }
        }
    }
}

fn highlight_code_line_to_html(
    line: &str,
    style: CommentStyle,
    is_rust: bool,
    in_block_comment: &mut bool,
    needles: &[String],
    match_count: &mut usize,
    active_set: &mut bool,
) -> String {
    let tokens = tokenize_code_line(line, style, is_rust, in_block_comment);
    let remaining = MAX_HIGHLIGHT_MARKS.saturating_sub(*match_count);
    let ranges = find_highlight_ranges(line, needles, remaining);
    let mut out = String::with_capacity(line.len() + tokens.len() * 24 + ranges.len() * 32);

    if ranges.is_empty() {
        emit_syntax_tokens_slice(&mut out, line, 0, line.len(), &tokens);
        return out;
    }

    let mut cursor = 0usize;
    for (start, end) in ranges {
        if *match_count >= MAX_HIGHLIGHT_MARKS {
            break;
        }
        if start > cursor {
            emit_syntax_tokens_slice(&mut out, line, cursor, start, &tokens);
        }
        let cls = if !*active_set {
            *active_set = true;
            "lumen-hit lumen-hit-active"
        } else {
            "lumen-hit"
        };
        out.push_str("<mark class=\"");
        out.push_str(cls);
        out.push_str("\">");
        emit_syntax_tokens_slice(&mut out, line, start, end, &tokens);
        out.push_str("</mark>");
        *match_count += 1;
        cursor = end;
    }
    if cursor < line.len() {
        emit_syntax_tokens_slice(&mut out, line, cursor, line.len(), &tokens);
    }
    out
}

fn parse_pptx_slide_number(name: &str) -> Option<u32> {
    let inner = name
        .strip_prefix("ppt/slides/slide")?
        .strip_suffix(".xml")?;
    if inner.is_empty() || !inner.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    inner.parse::<u32>().ok()
}

fn push_xml_general_ref(
    out: &mut String,
    reference: quick_xml::events::BytesRef<'_>,
) -> Result<(), String> {
    if let Some(ch) = reference
        .resolve_char_ref()
        .map_err(|e| format!("invalid XML char ref: {e}"))?
    {
        out.push(ch);
    } else {
        let name = reference.into_inner();
        if let Some(resolved) = resolve_xml_entity(&name) {
            out.push_str(resolved);
        }
    }
    Ok(())
}

fn extract_pptx_slide_paragraphs(xml: &str) -> Result<Vec<String>, String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0usize;
    let mut in_paragraph = false;
    let mut in_text = false;
    let mut current_para = String::new();
    let mut paragraphs = Vec::new();

    loop {
        let (_, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("invalid slide xml: {e}"))?;
        match event {
            Event::Start(node) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err("slide XML depth limit exceeded".to_string());
                }
                match node.local_name().as_ref() {
                    "p" => {
                        in_paragraph = true;
                        current_para.clear();
                    }
                    "t" if in_paragraph => {
                        in_text = true;
                    }
                    "br" if in_paragraph => {
                        current_para.push('\n');
                    }
                    _ => {}
                }
            }
            Event::End(node) => {
                depth = depth.saturating_sub(1);
                match node.local_name().as_ref() {
                    "t" => in_text = false,
                    "p" => {
                        in_paragraph = false;
                        in_text = false;
                        let trimmed = current_para.trim();
                        if !trimmed.is_empty() {
                            paragraphs.push(trimmed.to_string());
                        }
                        current_para.clear();
                    }
                    _ => {}
                }
            }
            Event::Text(text) if in_text => {
                current_para.push_str(&text.xml10_content());
            }
            Event::CData(text) if in_text => {
                current_para.push_str(&text.xml10_content());
            }
            Event::GeneralRef(entity) if in_text => {
                push_xml_general_ref(&mut current_para, entity)?;
            }
            Event::DocType(_) => return Err("XML DOCTYPE is not allowed".to_string()),
            Event::Eof => break,
            _ => {}
        }
    }

    Ok(paragraphs)
}

fn render_pptx_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let mut archive = match ZipArchive::new(Cursor::new(&bytes)) {
        Ok(a) => a,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法解析 .pptx 压缩包: {err}")
                } else {
                    format!("Could not decode .pptx archive: {err}")
                },
            };
        }
    };
    if archive.len() > MAX_DOCX_ENTRIES {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "PPTX 包含过多条目，无法安全预览",
                "PPTX contains too many entries to preview safely",
            )
            .to_string(),
        };
    }

    let mut slide_entries: Vec<(u32, String)> = (0..archive.len())
        .filter_map(|idx| {
            archive
                .name_for_index(idx)
                .and_then(|r| r.ok())
                .map(|s| s.into_owned())
        })
        .filter_map(|name| parse_pptx_slide_number(&name).map(|num| (num, name)))
        .collect();
    slide_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let total_slides = slide_entries.len();
    if total_slides == 0 {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "PPTX 文档未包含可预览的幻灯片",
                "PPTX document contains no slides to preview",
            )
            .to_string(),
        };
    }

    let truncated = total_slides > MAX_PPTX_SLIDES;
    let mut remaining_xml = MAX_DOCX_TOTAL_XML;
    let mut slides_html = String::new();
    for (num, entry_name) in slide_entries.into_iter().take(MAX_PPTX_SLIDES) {
        let xml = match read_zip_utf8_optional(
            &mut archive,
            &entry_name,
            MAX_PPTX_SLIDE_XML,
            &mut remaining_xml,
        ) {
            Ok(Some(xml)) => xml,
            Ok(None) => continue,
            Err(err) => {
                return PreviewOutcome::Unavailable {
                    path: path_str.to_string(),
                    reason: if is_zh {
                        format!("无法读取幻灯片 {num}: {err}")
                    } else {
                        format!("Could not decode slide {num}: {err}")
                    },
                };
            }
        };
        let paragraphs = match extract_pptx_slide_paragraphs(&xml) {
            Ok(p) => p,
            Err(err) => {
                return PreviewOutcome::Unavailable {
                    path: path_str.to_string(),
                    reason: if is_zh {
                        format!("无法解析幻灯片 {num}: {err}")
                    } else {
                        format!("Could not parse slide {num}: {err}")
                    },
                };
            }
        };
        let slide_label = if is_zh {
            format!("第 {num} 页")
        } else {
            format!("Slide {num}")
        };
        slides_html.push_str("<section class=\"lumen-pptx-slide\">");
        slides_html.push_str("<div class=\"lumen-pptx-slide-head\">");
        slides_html.push_str(&escape_html(&slide_label));
        slides_html.push_str("</div><div class=\"lumen-pptx-slide-body\">");
        if paragraphs.is_empty() {
            slides_html.push_str("<p class=\"lumen-pptx-empty\">");
            slides_html.push_str(l10n(
                is_zh,
                "（空白幻灯片或纯图形）",
                "(Blank slide or visual-only content)",
            ));
            slides_html.push_str("</p>");
        } else {
            for para in paragraphs {
                slides_html.push_str("<p>");
                let escaped = escape_html(&para).replace('\n', "<br>");
                slides_html.push_str(&escaped);
                slides_html.push_str("</p>");
            }
        }
        slides_html.push_str("</div></section>");
    }

    let truncation_note = if truncated {
        let msg = if is_zh {
            format!("仅显示前 {MAX_PPTX_SLIDES} 页幻灯片（共 {total_slides} 页）")
        } else {
            format!("Showing first {MAX_PPTX_SLIDES} of {total_slides} slides")
        };
        format!(
            "<div class=\"lumen-truncated-note\">{}</div>",
            escape_html(&msg)
        )
    } else {
        String::new()
    };

    let slide_unit = l10n(is_zh, "页幻灯片", "slides");
    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">PPTX · {total_slides} {slide_unit}</span></div>\
        <div class=\"lumen-pptx-stage\">{slides_html}{truncation_note}</div>",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "pptx",
        &body_html,
        "lumen-mode-word",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        520,
        locale,
        registry,
    )
}

fn validate_safe_http_url(raw: &str) -> Option<(String, String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    if trimmed.contains(['<', '>', '"', '\'']) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let (scheme, after_scheme) = if let Some(rest) = lower.strip_prefix("https://") {
        ("HTTPS", &trimmed[8..8 + rest.len()])
    } else {
        let rest = lower.strip_prefix("http://")?;
        ("HTTP", &trimmed[7..7 + rest.len()])
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.starts_with(['.', ':']) || authority.contains('@') {
        return None;
    }
    Some((
        scheme.to_string(),
        authority.to_string(),
        trimmed.to_string(),
    ))
}

fn parse_url_shortcut_fields(text: &str) -> (Option<String>, Option<String>) {
    let mut in_internet_shortcut = false;
    let mut url = None;
    let mut title = None;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_internet_shortcut = line[1..line.len() - 1]
                .trim()
                .eq_ignore_ascii_case("internetshortcut");
            continue;
        }
        if !in_internet_shortcut {
            continue;
        }
        if let Some((key, val)) = line.split_once('=') {
            let k = key.trim();
            let v = val.trim();
            if k.eq_ignore_ascii_case("url") && url.is_none() && !v.is_empty() {
                url = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("title") && title.is_none() && !v.is_empty() {
                title = Some(v.to_string());
            }
        }
    }
    (url, title)
}

fn parse_webloc_plist_fields(xml: &str) -> Result<(Option<String>, Option<String>), String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut current_key: Option<String> = None;
    let mut in_key = false;
    let mut in_string = false;
    let mut buf = String::new();
    let mut url = None;
    let mut title = None;
    let mut depth = 0usize;

    loop {
        let (_, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("invalid .webloc plist: {e}"))?;
        match event {
            Event::Start(node) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err("plist XML depth limit exceeded".to_string());
                }
                match node.local_name().as_ref() {
                    "key" => {
                        in_key = true;
                        buf.clear();
                    }
                    "string" => {
                        in_string = true;
                        buf.clear();
                    }
                    _ => {}
                }
            }
            Event::End(node) => {
                depth = depth.saturating_sub(1);
                match node.local_name().as_ref() {
                    "key" => {
                        in_key = false;
                        current_key = Some(buf.trim().to_string());
                        buf.clear();
                    }
                    "string" => {
                        in_string = false;
                        let val = buf.trim().to_string();
                        if !val.is_empty() {
                            if current_key.as_deref() == Some("URL") && url.is_none() {
                                url = Some(val);
                            } else if matches!(current_key.as_deref(), Some("Title" | "Name"))
                                && title.is_none()
                            {
                                title = Some(val);
                            }
                        }
                        current_key = None;
                        buf.clear();
                    }
                    _ => {}
                }
            }
            Event::Text(text) if in_key || in_string => {
                buf.push_str(&text.xml10_content());
            }
            Event::CData(text) if in_key || in_string => {
                buf.push_str(&text.xml10_content());
            }
            Event::GeneralRef(entity) if in_key || in_string => {
                push_xml_general_ref(&mut buf, entity)?;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((url, title))
}

fn render_link_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_LINK_FILE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let (raw_url, parsed_title) = if ext == "webloc" {
        if bytes.starts_with(b"bplist00") {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "暂不支持二进制 .webloc 快捷方式",
                    "Binary .webloc property lists are not supported",
                )
                .to_string(),
            };
        }
        let Some(text) = decode_html_text(&bytes) else {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "无法解码 .webloc 文件",
                    "Could not decode .webloc file",
                )
                .to_string(),
            };
        };
        match parse_webloc_plist_fields(&text) {
            Ok(fields) => fields,
            Err(err) => {
                return PreviewOutcome::Unavailable {
                    path: path_str.to_string(),
                    reason: if is_zh {
                        format!("无法解析 .webloc 文件: {err}")
                    } else {
                        format!("Could not parse .webloc file: {err}")
                    },
                };
            }
        }
    } else {
        let Some(text) = decode_html_text(&bytes) else {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: l10n(
                    is_zh,
                    "无法解码 .url 快捷方式",
                    "Could not decode .url shortcut",
                )
                .to_string(),
            };
        };
        parse_url_shortcut_fields(&text)
    };

    let Some((scheme, host, safe_url)) = raw_url.as_deref().and_then(validate_safe_http_url) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "快捷方式未包含有效的 http/https 链接",
                "Shortcut does not contain a valid http/https URL",
            )
            .to_string(),
        };
    };

    let display_title = parsed_title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(title)
                .to_string()
        });
    let offline_note = l10n(
        is_zh,
        "本地链接快捷方式 · 已禁用网络请求",
        "Local link shortcut · Network fetching disabled",
    );
    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {}</span></div>\
        <div class=\"lumen-link-stage\">\
          <div class=\"lumen-link-card\">\
            <div class=\"lumen-link-badges\">\
              <span class=\"lumen-remote-badge\">{}</span>\
              <span class=\"lumen-pdf-page-badge\">{}</span>\
            </div>\
            <h2 class=\"lumen-link-title\">{}</h2>\
            <div class=\"lumen-link-url\">{}</div>\
            <div class=\"lumen-link-note\">{}</div>\
          </div>\
        </div>",
        escape_html(title),
        escape_html(&ext.to_ascii_uppercase()),
        escape_html(&scheme),
        escape_html(&scheme),
        escape_html(&host),
        escape_html(&display_title),
        escape_html(&safe_url),
        escape_html(offline_note)
    );

    wrap_and_register(
        path_str,
        title,
        ext,
        &body_html,
        "lumen-mode-link",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        280,
        locale,
        registry,
    )
}

fn format_human_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn render_folder_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let preflight = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: localize_resident_reason(format!("Cannot access file: {err}"), is_zh),
            };
        }
    };
    if preflight.file_type().is_symlink() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "不支持预览符号链接目录",
                "Symlink directories are not previewed",
            )
            .to_string(),
        };
    }
    if is_path_cloud_placeholder_or_disallowed(path) {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(
                is_zh,
                "云端或受限目录无法本地枚举",
                "Cloud-only or restricted directory cannot be listed locally",
            )
            .to_string(),
        };
    }
    if !preflight.is_dir() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(is_zh, "目标不是有效文件夹", "Target is not a directory").to_string(),
        };
    }

    let read_dir = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法读取文件夹内容: {err}")
                } else {
                    format!("Could not read directory: {err}")
                },
            };
        }
    };

    struct FolderEntry {
        name: String,
        is_dir: bool,
        size: Option<u64>,
    }

    let mut entries = Vec::new();
    let mut total_count = 0usize;
    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        total_count += 1;
        // DirEntry::metadata() uses lstat / FindNextFileW metadata with zero child file reads.
        let (is_dir, size) = match entry.metadata() {
            Ok(meta) => {
                let dir = meta.is_dir();
                let sz = (!dir && meta.is_file()).then_some(meta.len());
                (dir, sz)
            }
            Err(_) => (entry.file_type().is_ok_and(|ft| ft.is_dir()), None),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if entries.len() < 4096 {
            entries.push(FolderEntry { name, is_dir, size });
        }
    }

    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    let truncated = total_count > MAX_FOLDER_PREVIEW_ENTRIES;
    entries.truncate(MAX_FOLDER_PREVIEW_ENTRIES);

    let item_unit = l10n(is_zh, "项", "items");
    let kind_folder = l10n(is_zh, "文件夹", "Folder");
    let mut list_html = String::new();
    if entries.is_empty() {
        list_html.push_str("<div class=\"lumen-sheet-empty\">");
        list_html.push_str(l10n(is_zh, "空文件夹", "Empty folder"));
        list_html.push_str("</div>");
    } else {
        list_html.push_str("<div class=\"lumen-folder-list\">");
        for item in &entries {
            let badge = if item.is_dir {
                kind_folder.to_string()
            } else {
                item.size.map(format_human_bytes).unwrap_or_default()
            };
            let kind_cls = if item.is_dir {
                "lumen-folder-row is-dir"
            } else {
                "lumen-folder-row"
            };
            list_html.push_str(&format!(
                "<div class=\"{kind_cls}\"><span class=\"lumen-folder-kind\">{}</span><span class=\"lumen-folder-name\">{}</span><span class=\"lumen-folder-meta\">{}</span></div>",
                if item.is_dir { "DIR" } else { "FILE" },
                escape_html(&item.name),
                escape_html(&badge)
            ));
        }
        list_html.push_str("</div>");
    }

    if truncated {
        let note = if is_zh {
            format!("仅显示前 {MAX_FOLDER_PREVIEW_ENTRIES} 项（共 {total_count} 项）")
        } else {
            format!("Showing first {MAX_FOLDER_PREVIEW_ENTRIES} of {total_count} items")
        };
        list_html.push_str(&format!(
            "<div class=\"lumen-truncated-note\">{}</div>",
            escape_html(&note)
        ));
    }

    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">{} · {total_count} {item_unit}</span></div>{list_html}",
        escape_html(title),
        l10n(is_zh, "文件夹", "FOLDER")
    );

    wrap_and_register(
        path_str,
        title,
        "folder",
        &body_html,
        "lumen-mode-folder",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        420,
        locale,
        registry,
    )
}

fn render_zip_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let bytes = match read_bytes_or_outcome(path, path_str, MAX_ARCHIVE_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };

    let mut archive = match ZipArchive::new(Cursor::new(&bytes)) {
        Ok(a) => a,
        Err(err) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: if is_zh {
                    format!("无法读取 .zip 压缩包: {err}")
                } else {
                    format!("Could not read .zip archive: {err}")
                },
            };
        }
    };

    let total_entries = archive.len();
    let shown = total_entries.min(MAX_ZIP_PREVIEW_ENTRIES);
    let mut rows_html = String::new();
    for i in 0..shown {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        let Ok(name) = entry.name().map(|s| s.into_owned()) else {
            continue;
        };
        let is_dir = entry.is_dir();
        let size_label = if is_dir {
            l10n(is_zh, "目录", "Dir").to_string()
        } else {
            format_human_bytes(entry.size())
        };
        let comp_label = if is_dir {
            "—".to_string()
        } else {
            format_human_bytes(entry.compressed_size())
        };
        rows_html.push_str(&format!(
            "<tr><td class=\"lumen-row-num\">{}</td><td>{}</td><td class=\"lumen-num\">{}</td><td class=\"lumen-num\">{}</td></tr>",
            i + 1,
            escape_html(&name),
            escape_html(&size_label),
            escape_html(&comp_label)
        ));
    }

    let entry_unit = l10n(is_zh, "项", "entries");
    let col_name = l10n(is_zh, "条目路径", "Path");
    let col_size = l10n(is_zh, "原始大小", "Size");
    let col_comp = l10n(is_zh, "压缩后", "Compressed");
    let table_html = if total_entries == 0 {
        format!(
            "<div class=\"lumen-sheet-empty\">{}</div>",
            l10n(is_zh, "空压缩包", "Empty archive")
        )
    } else {
        format!(
            "<div class=\"lumen-sheet-wrap\"><table class=\"lumen-grid-table lumen-zip-table\">\
            <thead><tr><th class=\"lumen-row-num\">#</th><th>{col_name}</th><th>{col_size}</th><th>{col_comp}</th></tr></thead>\
            <tbody>{rows_html}</tbody></table></div>"
        )
    };
    let truncation_note = if total_entries > MAX_ZIP_PREVIEW_ENTRIES {
        let msg = if is_zh {
            format!("仅显示前 {MAX_ZIP_PREVIEW_ENTRIES} 项（共 {total_entries} 项）")
        } else {
            format!("Showing first {MAX_ZIP_PREVIEW_ENTRIES} of {total_entries} entries")
        };
        format!(
            "<div class=\"lumen-truncated-note\">{}</div>",
            escape_html(&msg)
        )
    } else {
        String::new()
    };

    let body_html = format!(
        "<div class=\"lumen-file-header\"><span class=\"lumen-file-name\">{}</span><span class=\"lumen-file-meta\">ZIP · {total_entries} {entry_unit}</span></div>{table_html}{truncation_note}",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "zip",
        &body_html,
        "lumen-mode-zip",
        "",
        query,
        None,
        Vec::new(),
        0,
        0,
        0,
        460,
        locale,
        registry,
    )
}

fn media_mime_for_ext(ext: &str) -> Option<(&'static str, bool)> {
    match ext {
        "mp4" | "m4v" => Some(("video/mp4", true)),
        "mov" => Some(("video/quicktime", true)),
        "webm" => Some(("video/webm", true)),
        "mkv" => Some(("video/x-matroska", true)),
        "mp3" => Some(("audio/mpeg", false)),
        "wav" => Some(("audio/wav", false)),
        "m4a" => Some(("audio/mp4", false)),
        "ogg" => Some(("audio/ogg", false)),
        "flac" => Some(("audio/flac", false)),
        _ => None,
    }
}

fn render_media_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    ext: &str,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    let is_zh = is_zh_locale(locale);
    let Some((mime, is_video)) = media_mime_for_ext(ext) else {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: if is_zh {
                format!("暂不支持预览 .{ext} 媒体文件")
            } else {
                format!("Unsupported media format: .{ext}")
            },
        };
    };

    let bytes = match read_bytes_or_outcome(path, path_str, MAX_MEDIA_BYTES, is_zh) {
        Ok(bytes) => bytes,
        Err(outcome) => return *outcome,
    };
    if bytes.is_empty() {
        return PreviewOutcome::Unavailable {
            path: path_str.to_string(),
            reason: l10n(is_zh, "媒体文件为空", "Media file is empty").to_string(),
        };
    }

    let size_label = format_human_bytes(bytes.len() as u64);
    let media_token = generate_random_hex(12);
    let media_key = format!("media/{media_token}");
    registry.insert(media_key.clone(), mime.to_string(), bytes);
    let media_url = format!("{PREVIEW_ORIGIN}/{media_key}");

    let player_html = if is_video {
        format!(
            "<video class=\"lumen-media-player lumen-video-player\" controls preload=\"metadata\" src=\"{}\"></video>",
            escape_html(&media_url)
        )
    } else {
        format!(
            "<div class=\"lumen-audio-card\">\
              <div class=\"lumen-audio-title\">{}</div>\
              <audio class=\"lumen-media-player lumen-audio-player\" controls preload=\"metadata\" src=\"{}\"></audio>\
            </div>",
            escape_html(title),
            escape_html(&media_url)
        )
    };

    let body_html = format!(
        "<div class=\"lumen-media-stage\">{player_html}<div class=\"lumen-media-meta\">{} · {size_label}</div></div>",
        escape_html(&ext.to_ascii_uppercase())
    );

    wrap_and_register_with_media(
        path_str,
        title,
        ext,
        &body_html,
        "lumen-mode-media",
        "",
        None,
        Some(0),
        Vec::new(),
        0,
        0,
        0,
        if is_video { 480 } else { 240 },
        locale,
        registry,
        true,
    )
}

// MARK: - Image Header Parser

fn sniff_heif_brand(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 16 || bytes.get(4..8)? != b"ftyp" {
        return None;
    }
    let (header, size) = match u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) {
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        0 => (8, bytes.len()),
        size => (8, size as usize),
    };
    let size = size.min(bytes.len());
    let major = bytes.get(header..header + 4)?;
    let compatible = bytes.get(header + 8..size)?;
    let mut heif = false;
    for brand in std::iter::once(major).chain(compatible.as_chunks::<4>().0.iter().map(|c| &c[..]))
    {
        match brand {
            b"heic" | b"heix" | b"hevc" | b"hevx" => return Some("image/heic"),
            b"mif1" | b"msf1" => heif = true,
            _ => {}
        }
    }
    heif.then_some("image/heif")
}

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
    if let Some(heif_mime) = sniff_heif_brand(bytes) {
        return Some(heif_mime);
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

    // HEIC / HEIF ISOBMFF `meta` -> `iprp` -> `ipco` -> `ispe`
    if sniff_heif_brand(bytes).is_some() {
        return parse_heif_dimensions(bytes);
    }

    None
}

fn next_isobmff_box(slice: &[u8], offset: usize) -> Option<([u8; 4], usize, usize)> {
    let raw_size = u32::from_be_bytes(slice.get(offset..offset + 4)?.try_into().ok()?);
    let box_type: [u8; 4] = slice.get(offset + 4..offset + 8)?.try_into().ok()?;
    let (hdr_len, total_len) = match raw_size {
        0 => (8usize, slice.len().saturating_sub(offset)),
        1 => {
            let ext = u64::from_be_bytes(slice.get(offset + 8..offset + 16)?.try_into().ok()?);
            let total = usize::try_from(ext).ok()?;
            if total < 16 {
                return None;
            }
            (16usize, total)
        }
        s => {
            let total = s as usize;
            if total < 8 {
                return None;
            }
            (8usize, total)
        }
    };
    let end = offset.checked_add(total_len)?;
    if end > slice.len() || offset + hdr_len > end {
        return None;
    }
    Some((box_type, offset + hdr_len, end))
}

fn scan_ipco_ispe(ipco: &[u8]) -> Option<(u32, u32)> {
    let mut off = 0usize;
    let mut best: Option<(u32, u32)> = None;
    let mut count = 0usize;
    while off < ipco.len() && count < 128 {
        count += 1;
        let (kind, payload_start, end) = next_isobmff_box(ipco, off)?;
        if &kind == b"ispe" && end.saturating_sub(payload_start) >= 12 {
            let w = u32::from_be_bytes(ipco[payload_start + 4..payload_start + 8].try_into().ok()?);
            let h = u32::from_be_bytes(
                ipco[payload_start + 8..payload_start + 12]
                    .try_into()
                    .ok()?,
            );
            if w > 0
                && h > 0
                && best.is_none_or(|(bw, bh)| {
                    u64::from(w) * u64::from(h) > u64::from(bw) * u64::from(bh)
                })
            {
                best = Some((w, h));
            }
        }
        off = end;
    }
    best
}

fn parse_heif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut off = 0usize;
    let mut top_count = 0usize;
    while off < bytes.len() && top_count < 64 {
        top_count += 1;
        let (kind, payload_start, end) = next_isobmff_box(bytes, off)?;
        if &kind == b"meta" && end.saturating_sub(payload_start) > 4 {
            let meta_children = &bytes[payload_start + 4..end];
            let mut m_off = 0usize;
            let mut m_count = 0usize;
            while m_off < meta_children.len() && m_count < 64 {
                m_count += 1;
                let (m_kind, m_start, m_end) = next_isobmff_box(meta_children, m_off)?;
                if &m_kind == b"iprp" {
                    let iprp = &meta_children[m_start..m_end];
                    let mut p_off = 0usize;
                    let mut p_count = 0usize;
                    while p_off < iprp.len() && p_count < 64 {
                        p_count += 1;
                        let (p_kind, p_start, p_end) = next_isobmff_box(iprp, p_off)?;
                        if &p_kind == b"ipco"
                            && let Some(dims) = scan_ipco_ispe(&iprp[p_start..p_end])
                        {
                            return Some(dims);
                        }
                        p_off = p_end;
                    }
                }
                m_off = m_end;
            }
        }
        off = end;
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

// MARK: - Native Windows PDF & WIC Image Rendering

#[cfg(windows)]
mod win_native {
    use super::{
        MAX_ENCODED_IMAGE_BYTES, MAX_IMAGE_PREVIEW_SIDE, MAX_PDF_RENDER_DIM,
        MAX_RENDERED_PDF_PNG_BYTES, PdfInitOutcome, PdfRenderOutcome,
        compute_pdf_render_dimensions, compute_scaled_dimensions, parse_image_dimensions,
        resolve_pdf_target_page,
    };
    use std::path::Path;
    use std::ptr;
    use std::sync::Once;
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Foundation::IClosable,
        Storage::Streams::{
            DataReader, DataWriter, IRandomAccessStream, InMemoryRandomAccessStream,
        },
        Win32::{
            Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK},
            Graphics::Imaging::{
                CLSID_WICImagingFactory, CLSID_WICPngEncoder, GUID_ContainerFormatBmp,
                GUID_ContainerFormatGif, GUID_ContainerFormatHeif, GUID_ContainerFormatIco,
                GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_ContainerFormatWebp,
                GUID_WICPixelFormat8bppGray, GUID_WICPixelFormat16bppBGR555,
                GUID_WICPixelFormat16bppBGR565, GUID_WICPixelFormat16bppGray,
                GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat24bppRGB,
                GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppBGR101010,
                GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppRGB,
                GUID_WICPixelFormatBlackWhite, IWICBitmapFrameEncode, IWICBitmapSource,
                IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
                WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
                WICDecodeMetadataCacheOnDemand,
            },
            System::Com::StructuredStorage::IPropertyBag2,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage,
                CoInitializeEx, CoUninitialize, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
            },
            System::WinRT::CreateRandomAccessStreamOnFile,
            UI::Shell::SHCreateMemStream,
        },
        core::{GUID, HRESULT, HSTRING, Interface},
    };

    const MAX_WIC_INPUT_PIXELS: u64 = 64_000_000;
    const ERROR_WRONG_PASSWORD_HR: HRESULT = HRESULT(0x8007_052Bu32 as i32);

    static MTA_INIT: Once = Once::new();

    enum ComGuard {
        OwnedMta,
        ExistingMta,
        ForeignSta,
    }

    impl ComGuard {
        fn init() -> Option<Self> {
            MTA_INIT.call_once(|| {
                let _ = unsafe { CoIncrementMTAUsage() };
            });
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr == S_OK {
                Some(Self::OwnedMta)
            } else if hr == S_FALSE {
                Some(Self::ExistingMta)
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self::ForeignSta)
            } else {
                None
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if matches!(self, Self::OwnedMta | Self::ExistingMta) {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn run_in_mta<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
        let com = ComGuard::init()?;
        if matches!(com, ComGuard::ForeignSta) {
            return std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let _mta = ComGuard::init()?;
                        Some(work())
                    })
                    .join()
                    .ok()
                    .flatten()
            });
        }
        Some(work())
    }

    pub(super) fn render_pdf_page_png(
        pdf_bytes: &[u8],
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        if pdf_bytes.is_empty() || u32::try_from(pdf_bytes.len()).is_err() {
            return PdfRenderOutcome::Unavailable;
        }
        run_in_mta(|| render_pdf_page_inner(pdf_bytes, requested_page, matched_page))
            .unwrap_or(PdfRenderOutcome::Unavailable)
    }

    pub(super) fn render_pdf_file_page_png(
        path: &Path,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        let wide = HSTRING::from(path.as_os_str());
        run_in_mta(|| {
            let Ok(stream) =
                (unsafe { CreateRandomAccessStreamOnFile::<_, IRandomAccessStream>(&wide, 0) })
            else {
                return PdfRenderOutcome::Unavailable;
            };
            let outcome = render_pdf_from_stream(&stream, requested_page, matched_page);
            if let Ok(closable) = stream.cast::<IClosable>() {
                let _ = closable.Close();
            }
            outcome
        })
        .unwrap_or(PdfRenderOutcome::Unavailable)
    }

    pub(super) fn inspect_pdf_bytes_and_render_initial(
        pdf_bytes: &[u8],
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfInitOutcome {
        if pdf_bytes.is_empty() || u32::try_from(pdf_bytes.len()).is_err() {
            return PdfInitOutcome::Unavailable;
        }
        run_in_mta(|| {
            let Some((in_stream, ras)) = open_mta_pdf_bytes_stream(pdf_bytes) else {
                return PdfInitOutcome::Unavailable;
            };
            let outcome = inspect_pdf_from_stream(&ras, requested_page, matched_page);
            let _ = in_stream.Close();
            outcome
        })
        .unwrap_or(PdfInitOutcome::Unavailable)
    }

    pub(super) fn inspect_pdf_file_and_render_initial(
        path: &Path,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfInitOutcome {
        let wide = HSTRING::from(path.as_os_str());
        run_in_mta(|| {
            let Ok(stream) =
                (unsafe { CreateRandomAccessStreamOnFile::<_, IRandomAccessStream>(&wide, 0) })
            else {
                return PdfInitOutcome::Unavailable;
            };
            let outcome = inspect_pdf_from_stream(&stream, requested_page, matched_page);
            if let Ok(closable) = stream.cast::<IClosable>() {
                let _ = closable.Close();
            }
            outcome
        })
        .unwrap_or(PdfInitOutcome::Unavailable)
    }

    fn open_mta_pdf_bytes_stream(
        pdf_bytes: &[u8],
    ) -> Option<(InMemoryRandomAccessStream, IRandomAccessStream)> {
        let in_stream = InMemoryRandomAccessStream::new().ok()?;
        let Ok(writer) = DataWriter::CreateDataWriter(&in_stream) else {
            let _ = in_stream.Close();
            return None;
        };
        if writer.WriteBytes(pdf_bytes).is_err()
            || writer.StoreAsync().and_then(|op| op.join()).is_err()
        {
            let _ = writer.Close();
            let _ = in_stream.Close();
            return None;
        }
        let _ = writer.DetachStream();
        let _ = writer.Close();
        if in_stream.Seek(0).is_err() {
            let _ = in_stream.Close();
            return None;
        }
        let Ok(ras) = in_stream.cast::<IRandomAccessStream>() else {
            let _ = in_stream.Close();
            return None;
        };
        Some((in_stream, ras))
    }

    fn render_pdf_page_inner(
        pdf_bytes: &[u8],
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        let Some((in_stream, ras)) = open_mta_pdf_bytes_stream(pdf_bytes) else {
            return PdfRenderOutcome::Unavailable;
        };
        let outcome = render_pdf_from_stream(&ras, requested_page, matched_page);
        let _ = in_stream.Close();
        outcome
    }

    fn query_pdf_page_dims(doc: &PdfDocument, page_1based: usize) -> Option<(u32, u32)> {
        let page = doc.GetPage((page_1based - 1) as u32).ok()?;
        let size = page.Size().ok();
        let _ = page.Close();
        size.map(|sz| compute_pdf_render_dimensions(sz.Width, sz.Height, MAX_PDF_RENDER_DIM))
    }

    fn render_pdf_page_from_doc(
        doc: &PdfDocument,
        page_1based: usize,
    ) -> Option<(Vec<u8>, u32, u32)> {
        let page = doc.GetPage((page_1based - 1) as u32).ok()?;
        let Ok(size) = page.Size() else {
            let _ = page.Close();
            return None;
        };
        let (render_w, render_h) =
            compute_pdf_render_dimensions(size.Width, size.Height, MAX_PDF_RENDER_DIM);

        let Ok(options) = PdfPageRenderOptions::new() else {
            let _ = page.Close();
            return None;
        };
        let _ = options.SetDestinationWidth(render_w);
        let _ = options.SetDestinationHeight(render_h);
        let _ = options.SetBitmapEncoderId(CLSID_WICPngEncoder);
        let _ = options.SetIsIgnoringHighContrast(true);

        let Ok(out_stream) = InMemoryRandomAccessStream::new() else {
            let _ = page.Close();
            return None;
        };
        let (png_bytes, out_w, out_h) = if page
            .RenderWithOptionsToStreamAsync(&out_stream, &options)
            .and_then(|op| op.join())
            .is_ok()
        {
            let bytes = read_random_access_stream_bytes(&out_stream, MAX_RENDERED_PDF_PNG_BYTES);
            let _ = out_stream.Close();
            (bytes, render_w, render_h)
        } else {
            let _ = out_stream.Close();
            let Ok(fallback_stream) = InMemoryRandomAccessStream::new() else {
                let _ = page.Close();
                return None;
            };
            if page
                .RenderToStreamAsync(&fallback_stream)
                .and_then(|op| op.join())
                .is_err()
            {
                let _ = fallback_stream.Close();
                let _ = page.Close();
                return None;
            }
            let bytes =
                read_random_access_stream_bytes(&fallback_stream, MAX_RENDERED_PDF_PNG_BYTES);
            let _ = fallback_stream.Close();
            let (w, h) = bytes
                .as_deref()
                .and_then(parse_image_dimensions)
                .unwrap_or((render_w, render_h));
            (bytes, w, h)
        };
        let _ = page.Close();

        match png_bytes {
            Some(bytes) if !bytes.is_empty() => Some((bytes, out_w, out_h)),
            _ => None,
        }
    }

    fn render_pdf_from_stream(
        in_stream: &IRandomAccessStream,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        let doc = match PdfDocument::LoadFromStreamAsync(in_stream).and_then(|op| op.join()) {
            Ok(doc) => doc,
            Err(err) => {
                if err.code() == ERROR_WRONG_PASSWORD_HR {
                    return PdfRenderOutcome::PasswordProtected;
                }
                return PdfRenderOutcome::Unavailable;
            }
        };
        let total_pages = doc.PageCount().unwrap_or(0) as usize;
        if total_pages == 0 {
            let locked = doc.IsPasswordProtected().unwrap_or(false);
            return if locked {
                PdfRenderOutcome::PasswordProtected
            } else {
                PdfRenderOutcome::Unavailable
            };
        }

        let target_page = resolve_pdf_target_page(requested_page, matched_page, total_pages);
        match render_pdf_page_from_doc(&doc, target_page) {
            Some((png_bytes, out_w, out_h)) => PdfRenderOutcome::Rendered {
                png_bytes,
                width: out_w,
                height: out_h,
                current_page: target_page,
                total_pages,
            },
            None => PdfRenderOutcome::Unavailable,
        }
    }

    fn inspect_pdf_from_stream(
        in_stream: &IRandomAccessStream,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfInitOutcome {
        let doc = match PdfDocument::LoadFromStreamAsync(in_stream).and_then(|op| op.join()) {
            Ok(doc) => doc,
            Err(err) => {
                if err.code() == ERROR_WRONG_PASSWORD_HR {
                    return PdfInitOutcome::PasswordProtected;
                }
                return PdfInitOutcome::Unavailable;
            }
        };
        let total_pages = doc.PageCount().unwrap_or(0) as usize;
        if total_pages == 0 {
            let locked = doc.IsPasswordProtected().unwrap_or(false);
            return if locked {
                PdfInitOutcome::PasswordProtected
            } else {
                PdfInitOutcome::Unavailable
            };
        }

        let target_page = resolve_pdf_target_page(requested_page, matched_page, total_pages);
        let p1_dims = query_pdf_page_dims(&doc, 1).unwrap_or((850, 1100));
        let mut page_sizes = vec![p1_dims; total_pages];
        for page_num in 2..=total_pages.min(200) {
            if let Some(dims) = query_pdf_page_dims(&doc, page_num) {
                page_sizes[page_num - 1] = dims;
            }
        }
        if target_page > 200 {
            for extra in [target_page.saturating_sub(1), target_page, target_page + 1] {
                if extra >= 1
                    && extra <= total_pages
                    && let Some(dims) = query_pdf_page_dims(&doc, extra)
                {
                    page_sizes[extra - 1] = dims;
                }
            }
        }

        let Some((target_png, target_w, target_h)) = render_pdf_page_from_doc(&doc, target_page)
        else {
            return PdfInitOutcome::Unavailable;
        };
        page_sizes[target_page - 1] = (target_w, target_h);
        let mut preloaded_pages = vec![(target_page, target_png)];

        let neighbor = if target_page < total_pages {
            Some(target_page + 1)
        } else if target_page > 1 {
            Some(target_page - 1)
        } else {
            None
        };
        if let Some(adj_page) = neighbor
            && let Some((adj_png, adj_w, adj_h)) = render_pdf_page_from_doc(&doc, adj_page)
        {
            page_sizes[adj_page - 1] = (adj_w, adj_h);
            preloaded_pages.push((adj_page, adj_png));
        }

        PdfInitOutcome::Ready {
            total_pages,
            target_page,
            page_sizes,
            preloaded_pages,
        }
    }

    fn read_random_access_stream_bytes(
        stream: &InMemoryRandomAccessStream,
        max_bytes: u64,
    ) -> Option<Vec<u8>> {
        let size = stream.Size().ok()?;
        if size == 0 || size > max_bytes {
            return None;
        }
        let total = usize::try_from(size).ok()?;
        let input = stream.GetInputStreamAt(0).ok()?;
        let reader = DataReader::CreateDataReader(&input).ok()?;
        let mut out = Vec::with_capacity(total);
        while out.len() < total {
            let remaining = u32::try_from(total - out.len()).ok()?;
            let loaded = reader.LoadAsync(remaining).and_then(|op| op.join()).ok()?;
            if loaded == 0 {
                break;
            }
            let mut chunk = vec![0u8; loaded as usize];
            if reader.ReadBytes(&mut chunk).is_err() {
                let _ = reader.DetachStream();
                let _ = reader.Close();
                return None;
            }
            out.extend_from_slice(&chunk);
        }
        let _ = reader.DetachStream();
        let _ = reader.Close();
        (out.len() == total).then_some(out)
    }

    fn expected_wic_container(mime: &str) -> Option<GUID> {
        match mime {
            "image/png" => Some(GUID_ContainerFormatPng),
            "image/jpeg" => Some(GUID_ContainerFormatJpeg),
            "image/gif" => Some(GUID_ContainerFormatGif),
            "image/webp" => Some(GUID_ContainerFormatWebp),
            "image/bmp" => Some(GUID_ContainerFormatBmp),
            "image/x-icon" => Some(GUID_ContainerFormatIco),
            "image/heic" | "image/heif" => Some(GUID_ContainerFormatHeif),
            _ => None,
        }
    }

    fn is_known_opaque_format(format: &GUID) -> bool {
        *format == GUID_WICPixelFormat24bppBGR
            || *format == GUID_WICPixelFormat24bppRGB
            || *format == GUID_WICPixelFormat32bppBGR
            || *format == GUID_WICPixelFormat32bppRGB
            || *format == GUID_WICPixelFormat32bppBGR101010
            || *format == GUID_WICPixelFormat16bppBGR555
            || *format == GUID_WICPixelFormat16bppBGR565
            || *format == GUID_WICPixelFormat8bppGray
            || *format == GUID_WICPixelFormat16bppGray
            || *format == GUID_WICPixelFormatBlackWhite
    }

    fn convert_source(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        format: &GUID,
    ) -> Option<IWICBitmapSource> {
        let converter = unsafe { factory.CreateFormatConverter() }.ok()?;
        unsafe {
            converter.Initialize(
                source,
                format,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .ok()?;
        converter.cast().ok()
    }

    fn source_has_alpha(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        width: u32,
        height: u32,
    ) -> Option<(bool, Option<IWICBitmapSource>)> {
        let format = unsafe { source.GetPixelFormat() }.ok()?;
        if is_known_opaque_format(&format) {
            return Some((false, None));
        }
        let bgra = if format == GUID_WICPixelFormat32bppBGRA {
            source.clone()
        } else {
            convert_source(factory, source, &GUID_WICPixelFormat32bppBGRA)?
        };
        let stride = width.checked_mul(4)?;
        let len = usize::try_from(stride.checked_mul(height)?).ok()?;
        let mut pixels = vec![0u8; len];
        unsafe { bgra.CopyPixels(ptr::null(), stride, &mut pixels) }.ok()?;
        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 255);
        Some((has_alpha, Some(bgra)))
    }

    fn set_jpeg_quality(bag: &IPropertyBag2, quality: f32) -> windows::core::Result<()> {
        const VT_R4: u16 = 4;
        const PROPBAG2_TYPE_DATA: u32 = 1;

        #[repr(C)]
        struct RawPropBag2 {
            dw_type: u32,
            vt: u16,
            cf_type: u16,
            dw_hint: u32,
            pstr_name: *mut u16,
            clsid: GUID,
        }

        #[repr(C)]
        union RawVariantData {
            flt_val: f32,
            _record: [*mut core::ffi::c_void; 2],
        }

        #[repr(C)]
        struct RawVariant {
            vt: u16,
            w_reserved1: u16,
            w_reserved2: u16,
            w_reserved3: u16,
            data: RawVariantData,
        }

        type WriteFn = unsafe extern "system" fn(
            this: *mut core::ffi::c_void,
            cproperties: u32,
            ppropbag: *const RawPropBag2,
            pvarvalue: *const RawVariant,
        ) -> HRESULT;

        let mut name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
        let prop = RawPropBag2 {
            dw_type: PROPBAG2_TYPE_DATA,
            vt: VT_R4,
            cf_type: 0,
            dw_hint: 0,
            pstr_name: name.as_mut_ptr(),
            clsid: GUID::zeroed(),
        };
        let val = RawVariant {
            vt: VT_R4,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            data: RawVariantData { flt_val: quality },
        };
        let raw = bag.as_raw();
        let vtbl = unsafe { *raw.cast::<*const *const core::ffi::c_void>() };
        let write_fn: WriteFn =
            unsafe { std::mem::transmute::<*const core::ffi::c_void, WriteFn>(*vtbl.add(4)) };
        unsafe { write_fn(raw, 1, &prop, &val) }.ok()
    }

    fn read_istream_bytes(stream: &IStream, max_bytes: usize) -> Option<Vec<u8>> {
        let mut stat = STATSTG::default();
        unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.ok()?;
        if stat.cbSize == 0 || stat.cbSize > max_bytes as u64 {
            return None;
        }
        let total = usize::try_from(stat.cbSize).ok()?;
        unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }.ok()?;
        let mut out = vec![0u8; total];
        let mut offset = 0usize;
        while offset < total {
            let chunk = u32::try_from(total - offset).unwrap_or(u32::MAX);
            let mut read = 0u32;
            let hr =
                unsafe { stream.Read(out[offset..].as_mut_ptr().cast(), chunk, Some(&mut read)) };
            if hr.is_err() || read == 0 {
                return None;
            }
            offset += read as usize;
        }
        Some(out)
    }

    fn encode_wic_source(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        bgra_source: Option<&IWICBitmapSource>,
        width: u32,
        height: u32,
        as_jpeg: bool,
        jpeg_quality: f32,
    ) -> Option<Vec<u8>> {
        let out_container = if as_jpeg {
            GUID_ContainerFormatJpeg
        } else {
            GUID_ContainerFormatPng
        };
        let out_stream = unsafe { SHCreateMemStream(None) }?;
        let encoder = unsafe { factory.CreateEncoder(&out_container, ptr::null()) }.ok()?;
        unsafe { encoder.Initialize(&out_stream, WICBitmapEncoderNoCache) }.ok()?;

        let mut frame_encode: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        unsafe { encoder.CreateNewFrame(&mut frame_encode, &mut props) }.ok()?;
        let frame_encode = frame_encode?;
        if as_jpeg && let Some(bag) = props.as_ref() {
            set_jpeg_quality(bag, jpeg_quality).ok()?;
        }
        unsafe { frame_encode.Initialize(props.as_ref()) }.ok()?;
        unsafe { frame_encode.SetSize(width, height) }.ok()?;

        let mut target_fmt = if as_jpeg {
            GUID_WICPixelFormat24bppBGR
        } else {
            GUID_WICPixelFormat32bppBGRA
        };
        unsafe { frame_encode.SetPixelFormat(&mut target_fmt) }.ok()?;
        let encode_source = if !as_jpeg
            && target_fmt == GUID_WICPixelFormat32bppBGRA
            && let Some(bgra) = bgra_source
        {
            bgra.clone()
        } else if unsafe { source.GetPixelFormat() }.ok()? == target_fmt {
            source.clone()
        } else {
            convert_source(factory, source, &target_fmt)?
        };
        unsafe { frame_encode.WriteSource(&encode_source, ptr::null()) }.ok()?;
        unsafe { frame_encode.Commit() }.ok()?;
        unsafe { encoder.Commit() }.ok()?;
        read_istream_bytes(&out_stream, MAX_ENCODED_IMAGE_BYTES)
    }

    pub(super) fn process_image_with_wic(
        bytes: &[u8],
        expected_mime: &'static str,
    ) -> Option<(u32, u32, &'static str, Vec<u8>)> {
        let expected_container = expected_wic_container(expected_mime)?;
        let _ = u32::try_from(bytes.len()).ok()?;
        run_in_mta(|| {
            let factory: IWICImagingFactory =
                unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                    .ok()?;
            let in_stream = unsafe { SHCreateMemStream(Some(bytes)) }?;
            let decoder = unsafe {
                factory.CreateDecoderFromStream(
                    &in_stream,
                    ptr::null(),
                    WICDecodeMetadataCacheOnDemand,
                )
            }
            .ok()?;
            let container = unsafe { decoder.GetContainerFormat() }.ok()?;
            if container != expected_container {
                return None;
            }
            if unsafe { decoder.GetFrameCount() }.ok()? == 0 {
                return None;
            }
            let frame = unsafe { decoder.GetFrame(0) }.ok()?;
            let (mut orig_w, mut orig_h) = (0u32, 0u32);
            unsafe { frame.GetSize(&mut orig_w, &mut orig_h) }.ok()?;
            if orig_w == 0
                || orig_h == 0
                || u64::from(orig_w).checked_mul(u64::from(orig_h))? > MAX_WIC_INPUT_PIXELS
            {
                return None;
            }

            if orig_w <= MAX_IMAGE_PREVIEW_SIDE
                && orig_h <= MAX_IMAGE_PREVIEW_SIDE
                && bytes.len() <= MAX_ENCODED_IMAGE_BYTES
                && matches!(
                    expected_mime,
                    "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                )
            {
                return Some((orig_w, orig_h, expected_mime, bytes.to_vec()));
            }

            let (out_w, out_h, source): (u32, u32, IWICBitmapSource) =
                if orig_w > MAX_IMAGE_PREVIEW_SIDE || orig_h > MAX_IMAGE_PREVIEW_SIDE {
                    let (sw, sh) =
                        compute_scaled_dimensions(orig_w, orig_h, MAX_IMAGE_PREVIEW_SIDE);
                    let scaler = unsafe { factory.CreateBitmapScaler() }.ok()?;
                    unsafe { scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant) }
                        .ok()?;
                    (sw, sh, scaler.cast().ok()?)
                } else {
                    (orig_w, orig_h, frame.cast().ok()?)
                };

            let (has_alpha, bgra_source) = source_has_alpha(&factory, &source, out_w, out_h)?;
            if !has_alpha
                && let Some(jpeg) = encode_wic_source(
                    &factory, &source, None, out_w, out_h, true, 0.86,
                )
                .or_else(|| encode_wic_source(&factory, &source, None, out_w, out_h, true, 0.70))
            {
                return Some((orig_w, orig_h, "image/jpeg", jpeg));
            }

            if let Some(png) = encode_wic_source(
                &factory,
                &source,
                bgra_source.as_ref(),
                out_w,
                out_h,
                false,
                1.0,
            ) {
                return Some((orig_w, orig_h, "image/png", png));
            }
            if let Some(jpeg) = encode_wic_source(&factory, &source, None, out_w, out_h, true, 0.78)
            {
                return Some((orig_w, orig_h, "image/jpeg", jpeg));
            }
            None
        })
        .flatten()
    }
}

// MARK: - RTF Text Extractor

#[derive(Clone, Copy)]
struct RtfGroupState {
    uc: usize,
    skip: bool,
    codepage: u32,
}

fn is_skipped_rtf_destination(word: &str) -> bool {
    matches!(
        word,
        "fonttbl"
            | "colortbl"
            | "stylesheet"
            | "pict"
            | "object"
            | "info"
            | "header"
            | "headerl"
            | "headerr"
            | "headerf"
            | "footer"
            | "footerl"
            | "footerr"
            | "footerf"
            | "fldinst"
            | "listtable"
            | "listoverridetable"
            | "revtbl"
            | "rsidtbl"
            | "generator"
            | "themedata"
            | "colorschememapping"
            | "datastore"
            | "latentstyles"
            | "pgdsctbl"
            | "xmlnstbl"
            | "datafield"
            | "objdata"
    )
}

fn rtf_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn rtf_cp1252_byte(b: u8) -> char {
    match b {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8A => 'Š',
        0x8B => '‹',
        0x8C => 'Œ',
        0x8E => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9A => 'š',
        0x9B => '›',
        0x9C => 'œ',
        0x9E => 'ž',
        0x9F => 'Ÿ',
        _ => char::from(b),
    }
}

fn decode_rtf_codepage(codepage: u32, bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if codepage == 65001 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    #[cfg(windows)]
    if codepage != 1252
        && let Ok(len) = i32::try_from(bytes.len())
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MultiByteToWideChar(
                code_page: u32,
                flags: u32,
                multi_byte_str: *const u8,
                multi_byte_len: i32,
                wide_char_str: *mut u16,
                wide_char_len: i32,
            ) -> i32;
        }
        let wide_len = unsafe {
            MultiByteToWideChar(codepage, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0)
        };
        if wide_len > 0 {
            let mut wide = vec![0u16; wide_len as usize];
            let written = unsafe {
                MultiByteToWideChar(
                    codepage,
                    0,
                    bytes.as_ptr(),
                    len,
                    wide.as_mut_ptr(),
                    wide_len,
                )
            };
            if written > 0
                && let Ok(decoded) = String::from_utf16(&wide[..written as usize])
            {
                return decoded;
            }
        }
    }
    bytes.iter().map(|&b| rtf_cp1252_byte(b)).collect()
}

fn rtf_push_bounded(out: &mut String, text: &str) -> bool {
    if out.len() >= MAX_DOCUMENT_BYTES {
        return false;
    }
    let remaining = MAX_DOCUMENT_BYTES - out.len();
    if text.len() <= remaining {
        out.push_str(text);
        true
    } else {
        let mut end = remaining;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        out.push_str(&text[..end]);
        false
    }
}

fn rtf_push_char_bounded(out: &mut String, ch: char) -> bool {
    if out.len() + ch.len_utf8() > MAX_DOCUMENT_BYTES {
        return false;
    }
    out.push(ch);
    true
}

fn flush_rtf_hex_run(hex_buf: &mut Vec<u8>, codepage: u32, out: &mut String) -> bool {
    if hex_buf.is_empty() {
        return true;
    }
    let decoded = decode_rtf_codepage(codepage, hex_buf);
    hex_buf.clear();
    rtf_push_bounded(out, &decoded)
}

/// Extracts bounded plain text from an RTF document (`{\rtf...}`), skipping non-body
/// destinations and decoding `\uN` Unicode escapes and codepage `\'hh` runs safely.
pub fn extract_rtf_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_RTF_BYTES {
        return Err("RTF exceeds size limit".to_string());
    }
    let Some(start) = bytes.iter().position(|b| !b.is_ascii_whitespace()) else {
        return Err("empty RTF document".to_string());
    };
    if !bytes[start..].starts_with(b"{\\rtf") {
        return Err("invalid RTF header signature".to_string());
    }

    let mut stack = Vec::<RtfGroupState>::new();
    let mut doc_codepage = 1252u32;
    let mut hex_buf = Vec::<u8>::new();
    let mut pending_surrogate: Option<u16> = None;
    let mut out = String::new();
    let mut i = start;
    let mut at_group_start = false;

    let flush_surrogate = |surrogate: &mut Option<u16>, out: &mut String| -> bool {
        if surrogate.take().is_some() {
            return rtf_push_char_bounded(out, '\u{FFFD}');
        }
        true
    };

    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                if let Some(top) = stack.last()
                    && !top.skip
                {
                    if !flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                } else {
                    hex_buf.clear();
                    pending_surrogate = None;
                }
                if stack.len() >= MAX_RTF_DEPTH {
                    return Err("RTF group nesting exceeds limit".to_string());
                }
                let next = stack.last().copied().unwrap_or(RtfGroupState {
                    uc: 1,
                    skip: false,
                    codepage: doc_codepage,
                });
                stack.push(next);
                at_group_start = true;
                i += 1;
            }
            b'}' => {
                if let Some(top) = stack.last()
                    && !top.skip
                {
                    if !flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                } else {
                    hex_buf.clear();
                    pending_surrogate = None;
                }
                if stack.pop().is_none() {
                    return Err("unbalanced RTF closing brace".to_string());
                }
                at_group_start = false;
                i += 1;
                if stack.is_empty() {
                    break;
                }
            }
            b'\r' | b'\n' => {
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&next) = bytes.get(i) else {
                    break;
                };
                if next == b'\'' {
                    if let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
                        && let (Some(h), Some(l)) = (rtf_hex_nibble(hi), rtf_hex_nibble(lo))
                    {
                        if stack.last().is_some_and(|g| !g.skip) {
                            if !flush_surrogate(&mut pending_surrogate, &mut out) {
                                break;
                            }
                            hex_buf.push((h << 4) | l);
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                    at_group_start = false;
                    continue;
                }

                let skip = stack.last().is_none_or(|g| g.skip);
                let cp = stack.last().map_or(doc_codepage, |g| g.codepage);

                if !next.is_ascii_alphabetic() {
                    if !skip {
                        if !flush_rtf_hex_run(&mut hex_buf, cp, &mut out)
                            || !flush_surrogate(&mut pending_surrogate, &mut out)
                        {
                            break;
                        }
                    } else {
                        hex_buf.clear();
                        pending_surrogate = None;
                    }
                    match next {
                        b'*' => {
                            if let Some(top) = stack.last_mut()
                                && at_group_start
                            {
                                top.skip = true;
                            }
                        }
                        b'\\' | b'{' | b'}' if !skip => {
                            if !rtf_push_char_bounded(&mut out, next as char) {
                                break;
                            }
                        }
                        b'~' if !skip => {
                            if !rtf_push_char_bounded(&mut out, ' ') {
                                break;
                            }
                        }
                        b'_' if !skip => {
                            if !rtf_push_char_bounded(&mut out, '-') {
                                break;
                            }
                        }
                        b'\r' | b'\n' if !skip && !rtf_push_char_bounded(&mut out, '\n') => {
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                    at_group_start = false;
                    continue;
                }

                let word_start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = std::str::from_utf8(&bytes[word_start..i]).unwrap_or("");
                let param_start = i;
                if i < bytes.len() && bytes[i] == b'-' {
                    i += 1;
                }
                let digits_start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let param: Option<i32> = if i > digits_start {
                    std::str::from_utf8(&bytes[param_start..i])
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                } else {
                    i = param_start;
                    None
                };
                if bytes.get(i) == Some(&b' ') {
                    i += 1;
                }

                if word == "bin" {
                    let n = param.unwrap_or(0).max(0) as usize;
                    i = i.saturating_add(n).min(bytes.len());
                    at_group_start = false;
                    continue;
                }

                if word == "ansicpg"
                    && let Some(cpg) = param
                    && cpg > 0
                {
                    doc_codepage = cpg as u32;
                    for group in &mut stack {
                        group.codepage = doc_codepage;
                    }
                } else if word == "uc"
                    && let Some(uc) = param
                    && let Some(top) = stack.last_mut()
                {
                    top.uc = uc.clamp(0, 16) as usize;
                } else if is_skipped_rtf_destination(word)
                    && let Some(top) = stack.last_mut()
                {
                    top.skip = true;
                    hex_buf.clear();
                    pending_surrogate = None;
                    at_group_start = false;
                    continue;
                }

                if word == "u"
                    && let Some(raw_val) = param
                {
                    if !skip {
                        if !flush_rtf_hex_run(&mut hex_buf, cp, &mut out) {
                            break;
                        }
                        let unit = (raw_val & 0xFFFF) as u16;
                        if (0xD800..=0xDBFF).contains(&unit) {
                            if !flush_surrogate(&mut pending_surrogate, &mut out) {
                                break;
                            }
                            pending_surrogate = Some(unit);
                        } else if (0xDC00..=0xDFFF).contains(&unit) {
                            let ch = if let Some(hi) = pending_surrogate.take() {
                                let code = 0x10000
                                    + (((hi as u32 - 0xD800) << 10) | (unit as u32 - 0xDC00));
                                char::from_u32(code).unwrap_or('\u{FFFD}')
                            } else {
                                '\u{FFFD}'
                            };
                            if !rtf_push_char_bounded(&mut out, ch) {
                                break;
                            }
                        } else {
                            if !flush_surrogate(&mut pending_surrogate, &mut out) {
                                break;
                            }
                            if let Some(ch) = char::from_u32(unit as u32)
                                && !rtf_push_char_bounded(&mut out, ch)
                            {
                                break;
                            }
                        }
                    }
                    let mut to_skip = stack.last().map_or(1, |g| g.uc);
                    while to_skip > 0 && i < bytes.len() {
                        match bytes[i] {
                            b'\r' | b'\n' => i += 1,
                            b'{' | b'}' => break,
                            b'\\' => {
                                if bytes.get(i + 1) == Some(&b'\'')
                                    && bytes
                                        .get(i + 2)
                                        .is_some_and(|&c| rtf_hex_nibble(c).is_some())
                                    && bytes
                                        .get(i + 3)
                                        .is_some_and(|&c| rtf_hex_nibble(c).is_some())
                                {
                                    i += 4;
                                    to_skip -= 1;
                                } else if bytes.get(i + 1).is_some_and(|c| !c.is_ascii_alphabetic())
                                {
                                    i += 2;
                                    to_skip -= 1;
                                } else {
                                    break;
                                }
                            }
                            _ => {
                                i += 1;
                                to_skip -= 1;
                            }
                        }
                    }
                    at_group_start = false;
                    continue;
                }

                if !skip {
                    if !flush_rtf_hex_run(&mut hex_buf, cp, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                    let emit = match word {
                        "par" | "line" => Some('\n'),
                        "tab" => Some('\t'),
                        "emdash" => Some('—'),
                        "endash" => Some('–'),
                        "lquote" => Some('‘'),
                        "rquote" => Some('’'),
                        "ldblquote" => Some('“'),
                        "rdblquote" => Some('”'),
                        "bullet" => Some('•'),
                        _ => None,
                    };
                    if let Some(ch) = emit
                        && !rtf_push_char_bounded(&mut out, ch)
                    {
                        break;
                    }
                }
                at_group_start = false;
            }
            other => {
                if let Some(top) = stack.last()
                    && !top.skip
                {
                    if !flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                    if !rtf_push_char_bounded(&mut out, rtf_cp1252_byte(other)) {
                        break;
                    }
                }
                at_group_start = false;
                i += 1;
            }
        }
    }

    if let Some(top) = stack.last()
        && !top.skip
    {
        let _ = flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out);
        let _ = flush_surrogate(&mut pending_surrogate, &mut out);
    }

    Ok(out.trim().to_owned())
}

// MARK: - Strict Zero-Script SVG Sanitizer

const DROPPED_SVG_SUBTREE_TAGS: &[&str] = &[
    "script",
    "foreignobject",
    "iframe",
    "frame",
    "frameset",
    "object",
    "embed",
    "applet",
    "audio",
    "video",
    "canvas",
    "form",
    "input",
    "button",
    "textarea",
    "select",
    "option",
    "meta",
    "link",
    "base",
    "handler",
    "listener",
    "feimage",
    "metadata",
];

fn canonical_allowed_svg_tag(lower: &str) -> Option<&'static str> {
    match lower {
        "svg" => Some("svg"),
        "g" => Some("g"),
        "defs" => Some("defs"),
        "symbol" => Some("symbol"),
        "use" => Some("use"),
        "switch" => Some("switch"),
        "a" => Some("a"),
        "title" => Some("title"),
        "desc" => Some("desc"),
        "style" => Some("style"),
        "path" => Some("path"),
        "rect" => Some("rect"),
        "circle" => Some("circle"),
        "ellipse" => Some("ellipse"),
        "line" => Some("line"),
        "polyline" => Some("polyline"),
        "polygon" => Some("polygon"),
        "text" => Some("text"),
        "tspan" => Some("tspan"),
        "textpath" => Some("textPath"),
        "image" => Some("image"),
        "clippath" => Some("clipPath"),
        "mask" => Some("mask"),
        "pattern" => Some("pattern"),
        "marker" => Some("marker"),
        "lineargradient" => Some("linearGradient"),
        "radialgradient" => Some("radialGradient"),
        "stop" => Some("stop"),
        "filter" => Some("filter"),
        "feblend" => Some("feBlend"),
        "fecolormatrix" => Some("feColorMatrix"),
        "fecomponenttransfer" => Some("feComponentTransfer"),
        "fecomposite" => Some("feComposite"),
        "feconvolvematrix" => Some("feConvolveMatrix"),
        "fediffuselighting" => Some("feDiffuseLighting"),
        "fedisplacementmap" => Some("feDisplacementMap"),
        "fedistantlight" => Some("feDistantLight"),
        "fedropshadow" => Some("feDropShadow"),
        "feflood" => Some("feFlood"),
        "fefunca" => Some("feFuncA"),
        "fefuncb" => Some("feFuncB"),
        "fefuncg" => Some("feFuncG"),
        "fefuncr" => Some("feFuncR"),
        "fegaussianblur" => Some("feGaussianBlur"),
        "femerge" => Some("feMerge"),
        "femergenode" => Some("feMergeNode"),
        "femorphology" => Some("feMorphology"),
        "feoffset" => Some("feOffset"),
        "fepointlight" => Some("fePointLight"),
        "fespecularlighting" => Some("feSpecularLighting"),
        "fespotlight" => Some("feSpotLight"),
        "fetile" => Some("feTile"),
        "feturbulence" => Some("feTurbulence"),
        "animate" => Some("animate"),
        "animatemotion" => Some("animateMotion"),
        "animatetransform" => Some("animateTransform"),
        "set" => Some("set"),
        "mpath" => Some("mpath"),
        _ => None,
    }
}

fn is_safe_svg_fragment_ref(value: &str) -> bool {
    let decoded = decode_html_entities(value);
    let trimmed = decoded.trim();
    let Some(id) = trimmed.strip_prefix('#') else {
        return false;
    };
    !id.is_empty()
        && id.len() <= 128
        && !id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
}

fn contains_unsafe_svg_scheme(value: &str) -> bool {
    let decoded = decode_html_entities(value);
    let compact: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    compact.contains("javascript:")
        || compact.contains("vbscript:")
        || compact.contains("data:text/html")
        || compact.contains("data:image/svg")
        || compact.contains("http://")
        || compact.contains("https://")
        || compact.contains("file://")
        || compact.starts_with("//")
}

fn sanitize_svg_css_urls(raw: &str) -> Option<String> {
    let decoded = decode_html_entities(raw);
    let compact: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if compact.contains("@import")
        || compact.contains("expression(")
        || compact.contains("javascript:")
        || compact.contains("vbscript:")
        || compact.contains("-moz-binding")
        || compact.contains("behavior:")
    {
        return None;
    }

    let lower = decoded.to_ascii_lowercase();
    let mut scan = 0usize;
    while let Some(rel) = lower[scan..].find("url(") {
        let paren_start = scan + rel + 4;
        let close_rel = lower[paren_start..].find(')')?;
        let inner = decoded[paren_start..paren_start + close_rel]
            .trim()
            .trim_matches(['"', '\''])
            .trim();
        if !is_safe_svg_fragment_ref(inner) {
            return None;
        }
        scan = paren_start + close_rel + 1;
    }
    Some(decoded)
}

fn sanitize_svg_attr(
    tag: &str,
    raw_name: &str,
    local_name: &str,
    raw_val: &str,
) -> Option<(String, String)> {
    let lower_raw = raw_name.to_ascii_lowercase();
    let lower_local = local_name.to_ascii_lowercase();
    if lower_raw.starts_with("on") || lower_local.starts_with("on") {
        return None;
    }
    if matches!(
        lower_local.as_str(),
        "srcdoc" | "action" | "formaction" | "ping"
    ) {
        return None;
    }
    if !raw_name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
    {
        return None;
    }

    let decoded_val = decode_html_entities(raw_val);

    if lower_local == "href"
        || lower_raw == "xlink:href"
        || matches!(lower_local.as_str(), "src" | "data" | "poster")
    {
        let trimmed = decoded_val.trim();
        let allowed = if tag == "image" {
            is_safe_svg_fragment_ref(trimmed) || is_safe_raster_data_uri(trimmed)
        } else {
            is_safe_svg_fragment_ref(trimmed)
        };
        if !allowed {
            return None;
        }
        let emit_name = if lower_raw == "xlink:href" {
            "xlink:href"
        } else {
            "href"
        };
        return Some((emit_name.to_string(), trimmed.to_string()));
    }

    if matches!(
        tag,
        "animate" | "animateMotion" | "animateTransform" | "set"
    ) {
        if lower_local == "attributename" {
            let target = decoded_val.trim().to_ascii_lowercase();
            if target.starts_with("on")
                || matches!(
                    target.as_str(),
                    "href" | "xlink:href" | "src" | "data" | "action" | "formaction"
                )
            {
                return None;
            }
        }
        if matches!(lower_local.as_str(), "from" | "to" | "by" | "values")
            && contains_unsafe_svg_scheme(&decoded_val)
        {
            return None;
        }
    }

    if lower_local == "style"
        || matches!(
            lower_local.as_str(),
            "fill"
                | "stroke"
                | "clip-path"
                | "mask"
                | "filter"
                | "marker-start"
                | "marker-mid"
                | "marker-end"
                | "cursor"
        )
    {
        let clean_css = sanitize_svg_css_urls(&decoded_val)?;
        return Some((raw_name.to_string(), clean_css));
    }

    if contains_unsafe_svg_scheme(&decoded_val) {
        return None;
    }

    Some((raw_name.to_string(), decoded_val))
}

fn parse_svg_length_px(raw: &str) -> Option<u32> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let num_str = trimmed.strip_suffix("px").unwrap_or(&trimmed);
    let val: f64 = num_str.parse().ok()?;
    if val.is_finite() && val > 0.0 && val <= 16384.0 {
        Some(val.round().max(1.0) as u32)
    } else {
        None
    }
}

fn parse_svg_viewbox_dims(raw: &str) -> Option<(u32, u32)> {
    let nums: Vec<f64> = raw
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if nums.len() == 4
        && nums[2].is_finite()
        && nums[3].is_finite()
        && nums[2] > 0.0
        && nums[3] > 0.0
    {
        Some((
            nums[2].round().clamp(1.0, 16384.0) as u32,
            nums[3].round().clamp(1.0, 16384.0) as u32,
        ))
    } else {
        None
    }
}

/// Strictly sanitizes an SVG document: removes `<script>`, `<foreignObject>`, `<iframe>`,
/// `<object>`, `<embed>`, all `on*` event attributes, unsafe `javascript:`/`vbscript:`/`data:text/html`
/// URIs, and external `http://`/`https://` references while preserving safe `#id` fragments and geometry.
pub fn sanitize_svg(raw_svg: &str) -> Option<String> {
    sanitize_svg_with_dims(raw_svg).map(|(svg, _)| svg)
}

fn sanitize_svg_with_dims(raw_svg: &str) -> Option<(String, Option<(u32, u32)>)> {
    let mut reader = quick_xml::Reader::from_str(raw_svg);
    reader.config_mut().trim_text(false);
    let mut out = String::with_capacity(raw_svg.len());
    let mut depth = 0usize;
    let mut skip_depth = 0usize;
    let mut in_style = false;
    let mut style_buf = String::new();
    let mut saw_root_svg = false;
    let mut dims: Option<(u32, u32)> = None;
    let mut open_stack: Vec<Option<&'static str>> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(node)) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return None;
                }
                if skip_depth > 0 {
                    skip_depth += 1;
                    continue;
                }
                let qname = node.name();
                let raw_tag = qname.as_ref();
                let local_tag = raw_tag
                    .rsplit_once(':')
                    .map(|(_, l)| l)
                    .unwrap_or(raw_tag)
                    .to_ascii_lowercase();
                if DROPPED_SVG_SUBTREE_TAGS.contains(&local_tag.as_str()) {
                    skip_depth = 1;
                    continue;
                }
                let Some(canonical) = canonical_allowed_svg_tag(&local_tag) else {
                    open_stack.push(None);
                    continue;
                };
                if canonical == "svg" {
                    saw_root_svg = true;
                }
                if canonical == "style" {
                    in_style = true;
                    style_buf.clear();
                    open_stack.push(Some("style"));
                    out.push_str("<style>");
                    continue;
                }
                open_stack.push(Some(canonical));
                emit_sanitized_svg_tag(&mut out, canonical, &node, false, &mut dims);
            }
            Ok(Event::Empty(node)) => {
                if skip_depth > 0 {
                    continue;
                }
                let qname = node.name();
                let raw_tag = qname.as_ref();
                let local_tag = raw_tag
                    .rsplit_once(':')
                    .map(|(_, l)| l)
                    .unwrap_or(raw_tag)
                    .to_ascii_lowercase();
                if DROPPED_SVG_SUBTREE_TAGS.contains(&local_tag.as_str()) {
                    continue;
                }
                let Some(canonical) = canonical_allowed_svg_tag(&local_tag) else {
                    continue;
                };
                if canonical == "svg" {
                    saw_root_svg = true;
                }
                emit_sanitized_svg_tag(&mut out, canonical, &node, true, &mut dims);
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
                if skip_depth > 0 {
                    skip_depth -= 1;
                    continue;
                }
                if let Some(Some(canonical)) = open_stack.pop() {
                    if canonical == "style" && in_style {
                        if let Some(clean_css) = sanitize_svg_css_urls(&style_buf) {
                            out.push_str(&escape_html(&clean_css));
                        }
                        in_style = false;
                        style_buf.clear();
                    }
                    out.push_str(&format!("</{canonical}>"));
                }
            }
            Ok(Event::Text(text)) => {
                if skip_depth > 0 {
                    continue;
                }
                let content = text.xml10_content();
                if in_style {
                    style_buf.push_str(&content);
                } else {
                    out.push_str(&escape_html(&content));
                }
            }
            Ok(Event::CData(text)) => {
                if skip_depth > 0 {
                    continue;
                }
                let content = text.xml10_content();
                if in_style {
                    style_buf.push_str(&content);
                } else {
                    out.push_str(&escape_html(&content));
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if skip_depth > 0 {
                    continue;
                }
                if let Some(ch) = reference.resolve_char_ref().ok().flatten() {
                    let mut tmp = [0u8; 4];
                    let s = ch.encode_utf8(&mut tmp);
                    if in_style {
                        style_buf.push_str(s);
                    } else {
                        out.push_str(&escape_html(s));
                    }
                } else {
                    let name = reference.into_inner();
                    if let Some(resolved) = resolve_xml_entity(&name) {
                        if in_style {
                            style_buf.push_str(resolved);
                        } else {
                            out.push_str(&escape_html(resolved));
                        }
                    }
                }
            }
            Ok(Event::DocType(_) | Event::Comment(_) | Event::PI(_) | Event::Decl(_)) => {}
            Ok(Event::Eof) => break,
            Err(_) => return None,
        }
    }

    (saw_root_svg && !out.trim().is_empty()).then_some((out, dims))
}

fn emit_sanitized_svg_tag(
    out: &mut String,
    canonical: &str,
    node: &quick_xml::events::BytesStart<'_>,
    self_closing: bool,
    dims: &mut Option<(u32, u32)>,
) {
    out.push('<');
    out.push_str(canonical);
    let mut has_xmlns = false;
    let mut attr_w: Option<u32> = None;
    let mut attr_h: Option<u32> = None;
    let mut viewbox_dims: Option<(u32, u32)> = None;

    for attr in node.attributes().flatten() {
        let raw_name = attr.key.as_ref();
        let local_name = raw_name
            .rsplit_once(':')
            .map(|(_, l)| l)
            .unwrap_or(raw_name);
        let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        if raw_name.eq_ignore_ascii_case("xmlns") {
            has_xmlns = true;
            out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
            continue;
        }
        if raw_name.eq_ignore_ascii_case("xmlns:xlink") {
            out.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
            continue;
        }
        let Some((clean_name, clean_val)) =
            sanitize_svg_attr(canonical, raw_name, local_name, &val)
        else {
            continue;
        };
        if canonical == "svg" {
            if clean_name.eq_ignore_ascii_case("width") {
                attr_w = parse_svg_length_px(&clean_val);
            } else if clean_name.eq_ignore_ascii_case("height") {
                attr_h = parse_svg_length_px(&clean_val);
            } else if clean_name.eq_ignore_ascii_case("viewBox") {
                viewbox_dims = parse_svg_viewbox_dims(&clean_val);
            }
        }
        out.push(' ');
        out.push_str(&clean_name);
        out.push_str("=\"");
        out.push_str(&escape_html(&clean_val));
        out.push('"');
    }

    if canonical == "svg" {
        if !has_xmlns {
            out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
        }
        if dims.is_none() {
            *dims = match (attr_w, attr_h) {
                (Some(w), Some(h)) => Some((w, h)),
                _ => viewbox_dims,
            };
        }
    }

    if self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
    }
}

// MARK: - DOCX Extraction

fn extract_docx_html_cancellable(
    bytes: &[u8],
    is_zh: bool,
    registry: &mut PreviewResourceRegistry,
    cancel: Option<(&AtomicU64, u64)>,
) -> Result<String, String> {
    if is_render_cancelled(cancel) {
        return Err("__cancelled__".to_string());
    }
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
    if is_render_cancelled(cancel) {
        return Err("__cancelled__".to_string());
    }

    let mut registered_media: HashMap<String, String> = HashMap::new();
    let mut att_count = 0usize;
    let mut att_total_bytes = 0usize;

    let mut register_media = |rel_id: &str| -> Option<String> {
        if is_render_cancelled(cancel) {
            return None;
        }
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

    render_word_xml_to_html_cancellable(&doc_xml, is_zh, &mut register_media, &|| {
        is_render_cancelled(cancel)
    })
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

fn render_word_xml_to_html_cancellable(
    xml: &str,
    is_zh: bool,
    register_media: &mut dyn FnMut(&str) -> Option<String>,
    is_cancelled: &dyn Fn() -> bool,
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
    let mut table_depth = 0usize;
    let mut in_tr = false;
    let mut in_tc = false;
    let mut truncated = false;
    let mut event_ticks = 0usize;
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
        event_ticks = event_ticks.wrapping_add(1);
        if (event_ticks & 0xFF) == 0 && is_cancelled() {
            return Err("__cancelled__".to_string());
        }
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
                            table_depth += 1;
                            out.push_str("<div class=\"lumen-table-wrap\"><table><tbody>");
                        }
                        "tr" => {
                            in_tr = true;
                            out.push_str("<tr>");
                        }
                        "tc" => {
                            in_tc = true;
                            out.push_str("<td>");
                        }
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
                            let img_alt = l10n(is_zh, "图片", "Image");
                            if let Some(url) = register_media(&id) {
                                run_buf.push_str(&format!(
                                    "<img class=\"lumen-docx-img\" src=\"{}\" alt=\"{img_alt}\">",
                                    escape_html(&url)
                                ));
                            } else {
                                run_buf.push_str(&format!(
                                    "<span class=\"lumen-img-fallback\">{img_alt}</span>"
                                ));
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
                            if out.len() >= MAX_DOCX_PREVIEW_HTML_BYTES {
                                truncated = true;
                                break;
                            }
                        }
                        "tc" => {
                            if in_list {
                                out.push_str("</ul>");
                                in_list = false;
                            }
                            in_tc = false;
                            out.push_str("</td>");
                        }
                        "tr" => {
                            in_tr = false;
                            out.push_str("</tr>");
                        }
                        "tbl" => {
                            table_depth = table_depth.saturating_sub(1);
                            out.push_str("</tbody></table></div>");
                        }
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
    if in_tc {
        out.push_str("</td>");
    }
    if in_tr {
        out.push_str("</tr>");
    }
    for _ in 0..table_depth {
        out.push_str("</tbody></table></div>");
    }
    if truncated {
        let note = l10n(
            is_zh,
            "文档较长，已展示前段内容，按 Enter 使用 Word 查看完整文档",
            "Document is long; showing opening section. Press Enter to open in Word.",
        );
        out.push_str(&format!("<div class=\"lumen-truncated-note\">{note}</div>"));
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
    is_zh: bool,
}

impl<'a> MarkdownContext<'a> {
    fn new(base_dir: &'a Path, is_zh: bool, registry: &'a mut PreviewResourceRegistry) -> Self {
        Self {
            resolver: LocalSiblingImageResolver::new(base_dir, registry),
            used_slugs: HashMap::new(),
            is_zh,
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
                let sanitized = HTMLSanitizer::sanitize(&raw, self.is_zh, &mut |src| {
                    self.resolver.resolve(src)
                });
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
                        out.push_str(&HTMLSanitizer::sanitize(
                            &tag_snip,
                            self.is_zh,
                            &mut |src| self.resolver.resolve(src),
                        ));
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
                let fallback = l10n(self.is_zh, "远程图片", "Remote image");
                let label = if alt.trim().is_empty() {
                    url_host(&remote_url).unwrap_or(fallback).to_string()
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
                    l10n(
                        self.is_zh,
                        "云端图片（未下载）",
                        "Cloud image (not downloaded)",
                    )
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
    fn sanitize(
        html: &str,
        is_zh: bool,
        resolve_image: &mut dyn FnMut(&str) -> ResolvedImage,
    ) -> String {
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
                        let fallback = l10n(is_zh, "远程图片", "Remote image");
                        let label = if alt.trim().is_empty() {
                            url_host(&remote_url).unwrap_or(fallback)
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
                            l10n(is_zh, "云端图片（未下载）", "Cloud image (not downloaded)")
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

fn build_csp_meta(nonce: &str, allow_media_src: bool) -> String {
    if allow_media_src {
        format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {PREVIEW_ORIGIN} data:; media-src {PREVIEW_ORIGIN}; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';\">"
        )
    } else {
        format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {PREVIEW_ORIGIN} data:; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';\">"
        )
    }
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
    total_pages: usize,
    current_page: usize,
    viewport_height: i32,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    wrap_and_register_with_media(
        path_str,
        title,
        format,
        body_html,
        body_class,
        extra_css,
        query,
        precomputed_matches,
        sheet_names,
        active_sheet,
        total_pages,
        current_page,
        viewport_height,
        locale,
        registry,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn wrap_and_register_with_media(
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
    total_pages: usize,
    current_page: usize,
    viewport_height: i32,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
    allow_media_src: bool,
) -> PreviewOutcome {
    let html_lang = if is_zh_locale(locale) { "zh-CN" } else { "en" };
    let nonce = generate_random_hex(16);
    let token = generate_random_hex(12);
    let needles = extract_query_needles(query);
    let match_count = precomputed_matches
        .unwrap_or_else(|| count_html_text_matches(body_html, &needles))
        .min(MAX_HIGHLIGHT_MARKS);
    let needles_json = encode_json_string_array(&needles);

    let csp = build_csp_meta(&nonce, allow_media_src);
    let css = base_document_css();
    let combined_css = if extra_css.is_empty() {
        css.to_string()
    } else {
        format!("{extra_css}\n{css}")
    };

    if !format.eq_ignore_ascii_case("pdf") {
        registry.clear_active_pdf();
    }

    let pdf_script = if format.eq_ignore_ascii_case("pdf") && body_class == "lumen-mode-pdf" {
        continuous_pdf_script()
    } else {
        ""
    };

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}">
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
        el.classList.contains('lumen-pdf-header') ||
        el.classList.contains('lumen-pdf-page-badge') ||
        el.classList.contains('lumen-image-meta') ||
        el.classList.contains('lumen-pptx-slide-head') ||
        el.classList.contains('lumen-folder-kind') ||
        el.classList.contains('lumen-folder-meta') ||
        el.classList.contains('lumen-link-badges') ||
        el.classList.contains('lumen-link-note') ||
        el.classList.contains('lumen-media-meta')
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
{pdf_script}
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
        total_pages,
        current_page,
    })
}

fn continuous_pdf_script() -> &'static str {
    r#"(function() {
  const stream = document.getElementById('lumen-pdf-stream');
  if (!stream) return;
  const UI_ORIGIN = 'https://lumen-ui.invalid';
  const totalPages = Math.max(1, Number(stream.getAttribute('data-total') || '1'));
  const initialPage = Math.max(1, Math.min(totalPages, Number(stream.getAttribute('data-initial-page') || '1')));
  const cards = Array.from(stream.querySelectorAll('.lumen-pdf-page-card'));
  if (cards.length === 0) return;

  let currentPage = initialPage;
  let zoom = 1.0;
  const MAX_CONCURRENT = 2;
  const pending = new Set();
  const inFlight = new Set();
  const loaded = new Set();

  function cardByPage(pageNum) {
    return cards[pageNum - 1] || null;
  }

  function bindImageHandlers(card, img, surface, pageNum) {
    if (img.dataset.bound === '1') return;
    img.dataset.bound = '1';
    img.addEventListener('load', () => {
      inFlight.delete(pageNum);
      loaded.add(pageNum);
      img.classList.remove('is-pending');
      if (surface) {
        surface.classList.remove('is-loading');
        if (img.naturalWidth > 0 && img.naturalHeight > 0) {
          surface.style.aspectRatio = img.naturalWidth + ' / ' + img.naturalHeight;
        }
      }
      drainQueue();
    });
    img.addEventListener('error', () => {
      inFlight.delete(pageNum);
      if (surface) surface.classList.remove('is-loading');
      drainQueue();
    });
  }

  cards.forEach((card, idx) => {
    const pageNum = idx + 1;
    const img = card.querySelector('.lumen-pdf-page-img');
    const surface = card.querySelector('.lumen-pdf-page-surface');
    if (!img) return;
    bindImageHandlers(card, img, surface, pageNum);
    if (img.getAttribute('src')) {
      if (img.complete && img.naturalWidth > 0) {
        loaded.add(pageNum);
        img.classList.remove('is-pending');
        if (surface) surface.classList.remove('is-loading');
      } else {
        inFlight.add(pageNum);
      }
    }
  });

  function startLoad(pageNum) {
    const card = cardByPage(pageNum);
    if (!card) return;
    const img = card.querySelector('.lumen-pdf-page-img');
    const surface = card.querySelector('.lumen-pdf-page-surface');
    if (!img) return;
    const src = img.getAttribute('data-src');
    if (!src) return;
    if (img.getAttribute('src') === src && loaded.has(pageNum)) return;
    inFlight.add(pageNum);
    if (surface && !loaded.has(pageNum)) {
      surface.classList.add('is-loading');
    }
    img.src = src;
  }

  function drainQueue() {
    while (inFlight.size < MAX_CONCURRENT && pending.size > 0) {
      let best = -1;
      let bestDist = Infinity;
      for (const p of pending) {
        const d = Math.abs(p - currentPage);
        if (d < bestDist) {
          bestDist = d;
          best = p;
        }
      }
      if (best < 1) break;
      pending.delete(best);
      startLoad(best);
    }
  }

  function enqueuePage(pageNum) {
    if (pageNum < 1 || pageNum > totalPages) return;
    if (loaded.has(pageNum) || inFlight.has(pageNum) || pending.has(pageNum)) return;
    pending.add(pageNum);
    drainQueue();
  }

  function pruneDistantPages(centerPage) {
    if (totalPages <= 24) return;
    for (const p of Array.from(loaded)) {
      if (Math.abs(p - centerPage) <= 18) continue;
      const card = cardByPage(p);
      if (!card) continue;
      const img = card.querySelector('.lumen-pdf-page-img');
      const surface = card.querySelector('.lumen-pdf-page-surface');
      if (!img) continue;
      img.removeAttribute('src');
      img.classList.add('is-pending');
      if (surface) surface.classList.add('is-loading');
      loaded.delete(p);
    }
  }

  function ensureWindowLoaded(centerPage) {
    for (let p = Math.max(1, centerPage - 1); p <= Math.min(totalPages, centerPage + 2); p++) {
      enqueuePage(p);
    }
    pruneDistantPages(centerPage);
  }

  function notifyParent() {
    try {
      window.parent.postMessage(
        {
          type: 'lumen-pdf-state',
          page: currentPage,
          total: totalPages,
          zoom: Math.round(zoom * 100)
        },
        UI_ORIGIN
      );
    } catch (_) {}
  }

  function detectCurrentPage() {
    const mid = window.innerHeight * 0.42;
    let bestPage = currentPage;
    let bestDist = Infinity;
    for (let i = 0; i < cards.length; i++) {
      const rect = cards[i].getBoundingClientRect();
      if (rect.top <= mid && rect.bottom >= mid) {
        bestPage = i + 1;
        break;
      }
      const dist = rect.top > mid ? rect.top - mid : mid - rect.bottom;
      if (dist < bestDist) {
        bestDist = dist;
        bestPage = i + 1;
      }
    }
    if (bestPage !== currentPage) {
      currentPage = bestPage;
      ensureWindowLoaded(currentPage);
      notifyParent();
    }
  }

  function scrollToPage(pageNum, smooth) {
    const clamped = Math.max(1, Math.min(totalPages, Number(pageNum) || 1));
    const card = cardByPage(clamped);
    if (!card) return;
    currentPage = clamped;
    ensureWindowLoaded(clamped);
    notifyParent();
    card.scrollIntoView({ block: 'start', inline: 'nearest', behavior: smooth ? 'smooth' : 'instant' });
  }

  function applyZoom(nextZoom) {
    const clamped = Math.max(0.6, Math.min(2.5, Math.round(nextZoom * 100) / 100));
    if (Math.abs(clamped - zoom) < 0.001) {
      notifyParent();
      return;
    }
    const maxBefore = Math.max(1, document.documentElement.scrollHeight - window.innerHeight);
    const ratio = maxBefore > 0 ? window.scrollY / maxBefore : 0;
    zoom = clamped;
    stream.style.setProperty('--pdf-zoom', zoom.toFixed(2));
    notifyParent();
    requestAnimationFrame(() => {
      const maxAfter = Math.max(0, document.documentElement.scrollHeight - window.innerHeight);
      if (maxAfter > 0 && ratio > 0) {
        window.scrollTo({ top: Math.round(maxAfter * ratio), behavior: 'instant' });
      }
      detectCurrentPage();
    });
  }

  if (typeof IntersectionObserver === 'function') {
    const observer = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (!entry.isIntersecting) return;
          const p = Number(entry.target.getAttribute('data-page') || '0');
          if (p >= 1) enqueuePage(p);
        });
      },
      { root: null, rootMargin: '1000px 0px', threshold: 0.01 }
    );
    cards.forEach((card) => observer.observe(card));
  }

  let scrollRaf = 0;
  window.addEventListener(
    'scroll',
    () => {
      if (scrollRaf) return;
      scrollRaf = requestAnimationFrame(() => {
        scrollRaf = 0;
        detectCurrentPage();
        ensureWindowLoaded(currentPage);
      });
    },
    { passive: true }
  );

  window.addEventListener(
    'wheel',
    (e) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      applyZoom(zoom + (e.deltaY < 0 ? 0.15 : -0.15));
    },
    { passive: false }
  );

  window.addEventListener('keydown', (e) => {
    const tag = e.target && e.target.tagName ? e.target.tagName.toUpperCase() : '';
    const inEditable = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
    if (!inEditable && (e.key === 'Escape' || e.code === 'Space' || e.key === ' ')) {
      e.preventDefault();
      try {
        window.parent.postMessage(
          { type: 'lumen-preview-key', key: e.key, code: e.code },
          UI_ORIGIN
        );
      } catch (_) {}
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !inEditable) {
      if (e.key === '=' || e.key === '+') {
        e.preventDefault();
        applyZoom(zoom + 0.15);
        return;
      }
      if (e.key === '-') {
        e.preventDefault();
        applyZoom(zoom - 0.15);
        return;
      }
      if (e.key === '0') {
        e.preventDefault();
        applyZoom(1.0);
        return;
      }
    }
    if (!inEditable && totalPages > 1) {
      if (e.key === 'PageUp' || e.key === 'ArrowLeft') {
        e.preventDefault();
        scrollToPage(Math.max(1, currentPage - 1), true);
      } else if (e.key === 'PageDown' || e.key === 'ArrowRight') {
        e.preventDefault();
        scrollToPage(Math.min(totalPages, currentPage + 1), true);
      }
    }
  });

  window.addEventListener('message', (event) => {
    if (event.source !== window.parent || event.origin !== UI_ORIGIN) return;
    const msg = event.data;
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'lumen-pdf-scroll-to') {
      scrollToPage(msg.page, true);
    } else if (msg.type === 'lumen-pdf-zoom') {
      if (msg.action === 'in') applyZoom(zoom + 0.15);
      else if (msg.action === 'out') applyZoom(zoom - 0.15);
      else if (msg.action === 'reset') applyZoom(1.0);
    }
  });

  if (initialPage > 1) {
    const initialCard = cardByPage(initialPage);
    if (initialCard && typeof initialCard.scrollIntoView === 'function') {
      initialCard.scrollIntoView({ block: 'start', inline: 'nearest', behavior: 'instant' });
    }
  }
  ensureWindowLoaded(currentPage);
  notifyParent();
})();"#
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
  --pdf-stage: #e5e1d9;
  --shadow-paper: 0 1px 4px rgba(0, 0, 0, 0.08), 0 6px 20px rgba(0, 0, 0, 0.05);
  --tok-kw: #8250df;
  --tok-str: #0a3069;
  --tok-cmt: #6e7781;
  --tok-num: #0550ae;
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
    --pdf-stage: #171614;
    --shadow-paper: 0 2px 10px rgba(0, 0, 0, 0.42);
    --tok-kw: #d2a8ff;
    --tok-str: #a5d6ff;
    --tok-cmt: #8b949e;
    --tok-num: #79c0ff;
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
.lumen-pdf-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 10px; }
.lumen-pdf-badges { display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.lumen-pdf-page-badge {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}
.lumen-pdf-title { margin: 0 0 12px; font-size: 15.5px; font-weight: 650; }
.lumen-pdf-page-frame {
  display: flex;
  justify-content: center;
  padding: 8px;
  margin-bottom: 14px;
  border-radius: 8px;
  background: var(--paper-stage);
  border: 1px solid var(--border-soft);
}
.lumen-pdf-page-img { max-height: 76vh; border-radius: 4px; }
body.lumen-mode-pdf {
  background: var(--pdf-stage);
  margin: 0;
  padding: 0;
  overflow: auto;
}
.lumen-pdf-stream {
  width: 100%;
  min-width: max-content;
  min-height: 100vh;
  box-sizing: border-box;
  padding: 16px 16px 32px;
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 14px;
}
.lumen-pdf-page-card {
  width: calc(min(100vw - 32px, 820px) * var(--pdf-zoom, 1));
  margin-left: auto;
  margin-right: auto;
  flex: 0 0 auto;
}
.lumen-pdf-page-surface {
  width: 100%;
  background: #ffffff;
  border-radius: 4px;
  overflow: hidden;
  box-shadow: 0 3px 14px rgba(0, 0, 0, 0.24);
  position: relative;
}
.lumen-pdf-page-surface.is-loading {
  background: linear-gradient(110deg, #f3f2ef 25%, #ffffff 42%, #f3f2ef 60%);
  background-size: 200% 100%;
}
.lumen-pdf-stream .lumen-pdf-page-img {
  display: block;
  width: 100%;
  height: 100%;
  max-height: none;
  border-radius: 0;
  object-fit: contain;
  transition: opacity 0.12s ease;
}
.lumen-pdf-stream .lumen-pdf-page-img.is-pending {
  opacity: 0;
}
.lumen-pdf-page-footer {
  margin-top: 5px;
  text-align: center;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  color: var(--text-secondary);
}
.lumen-pdf-excerpt-box {
  margin-top: 10px;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--surface-subtle);
  border: 1px solid var(--border-soft);
}
.lumen-pdf-excerpt-box--canvas {
  width: calc(min(100vw - 32px, 820px) * var(--pdf-zoom, 1));
  margin: 0 auto 4px;
  background: var(--surface);
  border: 1px solid var(--border);
}
.lumen-pdf-excerpt-box > summary {
  cursor: pointer;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
  user-select: none;
}
.lumen-pdf-excerpt-box[open] > summary { margin-bottom: 8px; }
.lumen-pdf-excerpt { white-space: pre-wrap; font-size: 13px; line-height: 1.65; }
.lumen-pdf-empty { color: var(--text-secondary); font-size: 13px; }
.lumen-rtf-body { white-space: pre-wrap; font-size: 13px; line-height: 1.68; word-break: break-word; }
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
.lumen-tok-kw { color: var(--tok-kw); font-weight: 550; }
.lumen-tok-str { color: var(--tok-str); }
.lumen-tok-cmt { color: var(--tok-cmt); font-style: italic; }
.lumen-tok-num { color: var(--tok-num); }
.lumen-pptx-stage { padding: 14px 16px 48px; display: flex; flex-direction: column; gap: 14px; }
.lumen-pptx-slide { max-width: 780px; width: 100%; margin: 0 auto; border-radius: 8px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow-paper); overflow: hidden; }
.lumen-pptx-slide-head { padding: 7px 14px; font-size: 11.5px; font-weight: 600; color: var(--text-secondary); background: var(--table-head); border-bottom: 1px solid var(--border-soft); }
.lumen-pptx-slide-body { padding: 14px 18px; font-size: 13.5px; line-height: 1.6; }
.lumen-pptx-slide-body p { margin: 0 0 8px; }
.lumen-pptx-slide-body p:last-child { margin-bottom: 0; }
.lumen-pptx-empty { color: var(--text-secondary); font-style: italic; }
.lumen-link-stage { min-height: calc(100vh - 44px); display: flex; align-items: center; justify-content: center; padding: 20px; background: var(--paper-stage); }
.lumen-link-card { max-width: 620px; width: 100%; padding: 20px 22px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow-paper); display: flex; flex-direction: column; gap: 10px; }
.lumen-link-badges { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.lumen-link-title { margin: 0; font-size: 16px; font-weight: 650; color: var(--text); }
.lumen-link-url { padding: 9px 11px; border-radius: 7px; background: var(--surface-code); border: 1px solid var(--border-soft); font-family: "Cascadia Mono", Consolas, monospace; font-size: 12px; color: var(--accent); word-break: break-all; user-select: text; }
.lumen-link-note { font-size: 11.5px; color: var(--text-secondary); }
.lumen-folder-list { display: flex; flex-direction: column; padding: 6px 0 36px; }
.lumen-folder-row { display: flex; align-items: center; gap: 10px; padding: 7px 14px; border-bottom: 1px solid var(--border-soft); font-size: 13px; }
.lumen-folder-row.is-dir .lumen-folder-name { font-weight: 600; }
.lumen-folder-kind { flex: 0 0 auto; font-family: "Cascadia Mono", Consolas, monospace; font-size: 10px; font-weight: 600; padding: 1px 6px; border-radius: 4px; background: var(--badge-bg); border: 1px solid var(--badge-border); color: var(--badge-text); }
.lumen-folder-name { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lumen-folder-meta { flex: 0 0 auto; font-size: 11.5px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
.lumen-media-stage { min-height: 100vh; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 12px; padding: 18px; background: var(--paper-stage); }
.lumen-video-player { max-width: 100%; max-height: calc(100vh - 68px); border-radius: 8px; background: #000000; box-shadow: var(--shadow-paper); }
.lumen-audio-card { max-width: 540px; width: 100%; padding: 18px 20px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow-paper); display: flex; flex-direction: column; gap: 12px; }
.lumen-audio-title { font-size: 14px; font-weight: 600; color: var(--text); word-break: break-word; }
.lumen-audio-player { width: 100%; }
.lumen-media-meta { font-size: 11.5px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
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
        let prefix = format!("src=\"{PREVIEW_ORIGIN}/preview/");
        let start = png_html
            .find(&prefix)
            .expect("PNG preview must embed virtual-origin preview asset URL");
        let rest = &png_html[start + prefix.len()..];
        let img_token = rest.split('"').next().unwrap();
        assert!(img_token.starts_with("img-"));
        assert!(!png_html.contains("data:image/"));
        let (mime, asset_bytes) = reg
            .get(img_token)
            .expect("PNG asset registered in registry");
        assert_eq!(mime, "image/png");
        assert_eq!(asset_bytes, png.as_slice());
        let resolved = crate::webview::resolve_virtual_request(
            &format!("{PREVIEW_ORIGIN}/preview/{img_token}"),
            &reg,
        );
        assert_eq!(resolved.status, 200);
        assert_eq!(resolved.body, png);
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
            "photo.heic",
            "shot.heif",
            "vector.svg",
            "memo.rtf",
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

    #[test]
    fn svg_sanitizer_strips_xss_vectors_and_preserves_safe_geometry() {
        let dirty = r###"<svg width="240" height="120" onload="alert(1)" ONMOUSEOVER="alert(2)">
            <defs>
                <linearGradient id="grad1"><stop offset="0%" stop-color="#0a66e0"/></linearGradient>
                <rect id="box" width="40" height="40"/>
            </defs>
            <script>alert('xss')</script>
            <foreignObject width="100" height="100"><body xmlns="http://www.w3.org/1999/xhtml"><script>alert(3)</script></body></foreignObject>
            <iframe src="https://evil.invalid/frame"></iframe>
            <object data="https://evil.invalid/obj"></object>
            <embed src="https://evil.invalid/emb"/>
            <style>@import url("https://evil.invalid/x.css"); .ok { fill: url(#grad1); } .bad { background: url(https://evil.invalid/t.png); }</style>
            <a href="javascript:alert(4)"><text x="10" y="20" ONCLICK="alert(5)">SafeLabel</text></a>
            <a xlink:href="https://evil.invalid/phish"><rect x="1" y="1" width="10" height="10"/></a>
            <a href="&#106;&#97;vascript:alert(6)"><circle cx="20" cy="20" r="5"/></a>
            <use xlink:href="https://evil.invalid/sprite.svg#x"/>
            <use href="#box" x="10" y="10" fill="url(#grad1)"/>
            <animate attributeName="href" onbegin="alert(7)" to="javascript:alert(8)" dur="1s"/>
            <circle cx="60" cy="60" r="30" fill="url(#grad1)" style="stroke: url(https://evil.invalid/s.png)"/>
        </svg>"###;

        let clean = sanitize_svg(dirty).expect("sanitized SVG");
        let lower = clean.to_ascii_lowercase();
        assert!(!lower.contains("<script"));
        assert!(!lower.contains("alert("));
        assert!(!lower.contains("onload"));
        assert!(!lower.contains("onmouseover"));
        assert!(!lower.contains("onclick"));
        assert!(!lower.contains("onbegin"));
        assert!(!lower.contains("javascript:"));
        assert!(!lower.contains("https://evil.invalid"));
        assert!(!lower.contains("<foreignobject"));
        assert!(!lower.contains("<iframe"));
        assert!(!lower.contains("<object"));
        assert!(!lower.contains("<embed"));
        assert!(!lower.contains("@import"));
        assert!(clean.contains("href=\"#box\""));
        assert!(clean.contains("fill=\"url(#grad1)\""));
        assert!(clean.contains("SafeLabel"));

        let temp = TempDirGuard::new("svg-preview");
        let svg_path = temp.0.join("diagram.svg");
        fs::write(&svg_path, dirty).unwrap();
        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview_with_options(&svg_path, None, &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready svg preview");
        };
        assert_eq!(payload.format, "svg");
        let html = doc_html(&reg, &payload);
        assert!(html.contains("<html lang=\"en\">"));
        assert!(html.contains("SVG · 240 × 120"));
        let prefix = format!("src=\"{PREVIEW_ORIGIN}/preview/");
        let start = html.find(&prefix).expect("svg virtual asset url");
        let token = html[start + prefix.len()..].split('"').next().unwrap();
        let (mime, svg_bytes) = reg.get(token).expect("svg bytes in registry");
        assert!(mime.starts_with("image/svg+xml"));
        let served = std::str::from_utf8(svg_bytes).unwrap();
        assert!(!served.to_ascii_lowercase().contains("<script"));
        assert!(served.contains("href=\"#box\""));
    }

    #[test]
    fn rtf_extractor_and_preview_decode_unicode_and_highlight_matches() {
        let rtf = concat!(
            r"{\rtf1\ansi\ansicpg1252\uc1",
            r"{\fonttbl{\f0 Arial;}}",
            r"{\*\generator SecretGen;}",
            r"{\pict\pngblip 89504e47}",
            r"Hello \u20013?\u25991? World!\par ",
            r"Quarterly \u-10179?\u-8576? Revenue Target\par ",
            r"Caf\'e9 notes}"
        );
        let extracted = extract_rtf_text(rtf.as_bytes()).expect("valid rtf");
        assert!(!extracted.contains("Arial"));
        assert!(!extracted.contains("SecretGen"));
        assert!(!extracted.contains("89504e47"));
        assert!(extracted.contains("Hello 中文 World!"));
        assert!(extracted.contains("Quarterly 🚀 Revenue Target"));
        assert!(extracted.contains("Café notes"));
        assert!(extract_rtf_text(b"not rtf").is_err());

        let temp = TempDirGuard::new("rtf-preview");
        let rtf_path = temp.0.join("memo.rtf");
        fs::write(&rtf_path, rtf.as_bytes()).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(en_payload) =
            render_preview_with_options(&rtf_path, Some("Revenue"), &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready rtf preview");
        };
        assert_eq!(en_payload.format, "rtf");
        assert_eq!(en_payload.match_count, 1);
        let en_html = doc_html(&reg, &en_payload);
        assert!(en_html.contains("<html lang=\"en\">"));
        assert!(en_html.contains("3 lines"));
        assert!(en_html.contains("<mark class=\"lumen-hit lumen-hit-active\">Revenue</mark>"));

        let PreviewOutcome::Ready(zh_payload) =
            render_preview_with_options(&rtf_path, Some("Revenue"), &mut reg, 0, 0, "zh-CN", None)
        else {
            panic!("expected ready zh rtf preview");
        };
        let zh_html = doc_html(&reg, &zh_payload);
        assert!(zh_html.contains("<html lang=\"zh-CN\">"));
        assert!(zh_html.contains("3 行"));
    }

    #[test]
    fn heic_heif_dimensions_scaling_bounds_and_pdf_localization_work() {
        // Construct minimal valid ISOBMFF HEIC container: ftyp + meta(iprp(ipco(ispe 4032x3024))).
        fn make_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + payload.len());
            out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(kind);
            out.extend_from_slice(payload);
            out
        }
        let mut ispe_payload = vec![0u8; 12];
        ispe_payload[4..8].copy_from_slice(&4032u32.to_be_bytes());
        ispe_payload[8..12].copy_from_slice(&3024u32.to_be_bytes());
        let ipco = make_box(b"ipco", &make_box(b"ispe", &ispe_payload));
        let iprp = make_box(b"iprp", &ipco);
        let mut meta_payload = vec![0u8; 4]; // FullBox version + flags
        meta_payload.extend_from_slice(&iprp);
        let meta = make_box(b"meta", &meta_payload);

        let mut ftyp_payload = Vec::new();
        ftyp_payload.extend_from_slice(b"heic");
        ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
        ftyp_payload.extend_from_slice(b"mif1heic");
        let mut heic = make_box(b"ftyp", &ftyp_payload);
        heic.extend_from_slice(&meta);

        assert_eq!(
            sniff_raster_image_mime(&heic, Some("heic")),
            Some("image/heic")
        );
        assert_eq!(parse_image_dimensions(&heic), Some((4032, 3024)));
        assert_eq!(compute_scaled_dimensions(4032, 3024, 1200), (1200, 900));
        assert_eq!(compute_scaled_dimensions(800, 2400, 1200), (400, 1200));
        assert_eq!(compute_scaled_dimensions(800, 600, 1200), (800, 600));

        let (rw, rh) = compute_pdf_render_dimensions(2400.0, 3200.0, MAX_PDF_RENDER_DIM);
        assert!(rw.max(rh) <= MAX_PDF_RENDER_DIM);
        assert_eq!((rw, rh), (1200, 1600));

        // PDF page clamp & matched_page fallback.
        assert_eq!(resolve_pdf_target_page(0, None, 10), 1);
        assert_eq!(resolve_pdf_target_page(0, Some(4), 10), 4);
        assert_eq!(resolve_pdf_target_page(0, Some(99), 10), 10);
        assert_eq!(resolve_pdf_target_page(3, Some(7), 10), 3);
        assert_eq!(resolve_pdf_target_page(99, None, 10), 10);
        assert_eq!(resolve_pdf_target_page(1, None, 0), 0);

        // Localized strings check (zh-CN vs en-US).
        let ph_en = render_placeholder_html_localized(
            "Doc.pdf",
            "C:\\Cloud\\Doc.pdf",
            "OneDrive",
            "n1",
            "en-US",
        );
        assert!(ph_en.contains("<html lang=\"en\">"));
        assert!(ph_en.contains("Cloud Placeholder · Zero Download"));
        assert!(!ph_en.contains("仅云端占位"));

        let ph_zh = render_placeholder_html_localized(
            "Doc.pdf",
            "C:\\Cloud\\Doc.pdf",
            "OneDrive",
            "n1",
            "zh-CN",
        );
        assert!(ph_zh.contains("<html lang=\"zh-CN\">"));
        assert!(ph_zh.contains("仅云端占位 · 零下载"));

        assert!(
            unsupported_preview_reason_localized(Path::new("video.mp4"), "zh-CN")
                .unwrap()
                .contains("暂不支持预览")
        );
        assert!(
            unsupported_preview_reason_localized(Path::new("video.mp4"), "en-US")
                .unwrap()
                .contains("Preview is not supported")
        );

        let temp = TempDirGuard::new("pdf-locale");
        let pdf_path = temp.0.join("sample.pdf");
        fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n").unwrap();
        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(pdf_en) =
            render_preview_with_options(&pdf_path, None, &mut reg, 0, 2, "en-US", None)
        else {
            panic!("expected ready en pdf preview");
        };
        let en_html = doc_html(&reg, &pdf_en);
        assert!(en_html.contains("<html lang=\"en\">"));
        assert!(en_html.contains("No indexed text excerpt is available for this PDF."));

        let PreviewOutcome::Ready(pdf_zh) =
            render_preview_with_options(&pdf_path, None, &mut reg, 0, 2, "zh-CN", None)
        else {
            panic!("expected ready zh pdf preview");
        };
        let zh_html = doc_html(&reg, &pdf_zh);
        assert!(zh_html.contains("<html lang=\"zh-CN\">"));
        assert!(zh_html.contains("此 PDF 尚未提取正文摘要"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_native_pdf_renderer_outputs_valid_png_for_multipage_and_stream_paths() {
        fn build_valid_two_page_pdf() -> Vec<u8> {
            let objs = [
                "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
                "2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
                "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 360] >>\nendobj\n",
                "4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 240] >>\nendobj\n",
            ];
            let mut out = Vec::from(b"%PDF-1.4\n".as_slice());
            let mut offsets = Vec::with_capacity(objs.len());
            for obj in objs {
                offsets.push(out.len());
                out.extend_from_slice(obj.as_bytes());
            }
            let xref_pos = out.len();
            out.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
            for off in offsets {
                out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
            }
            out.extend_from_slice(
                format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
                    .as_bytes(),
            );
            out
        }

        let pdf_bytes = build_valid_two_page_pdf();
        match win_native::render_pdf_page_png(&pdf_bytes, 1, None) {
            PdfRenderOutcome::Rendered {
                png_bytes,
                width,
                height,
                current_page,
                total_pages,
            } => {
                assert_eq!(current_page, 1);
                assert_eq!(total_pages, 2);
                assert!(height > width);
                assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            }
            other => panic!("expected Rendered page 1, got {other:?}"),
        }

        match win_native::render_pdf_page_png(&pdf_bytes, 2, None) {
            PdfRenderOutcome::Rendered {
                png_bytes,
                width,
                height,
                current_page,
                total_pages,
            } => {
                assert_eq!(current_page, 2);
                assert_eq!(total_pages, 2);
                assert!(width > height);
                assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            }
            other => panic!("expected Rendered page 2, got {other:?}"),
        }

        let temp = TempDirGuard::new("win-pdf-stream");
        let pdf_path = temp.0.join("two-page.pdf");
        fs::write(&pdf_path, &pdf_bytes).unwrap();
        match win_native::render_pdf_file_page_png(&pdf_path, 2, None) {
            PdfRenderOutcome::Rendered {
                png_bytes,
                current_page,
                total_pages,
                ..
            } => {
                assert_eq!(current_page, 2);
                assert_eq!(total_pages, 2);
                assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
            }
            other => panic!("expected Rendered stream page 2, got {other:?}"),
        }

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview_with_options(&pdf_path, None, &mut reg, 0, 1, "zh-CN", None)
        else {
            panic!("expected ready multi-page PDF payload");
        };
        assert_eq!(payload.current_page, 1);
        assert_eq!(payload.total_pages, 2);
        let html = doc_html(&reg, &payload);
        assert!(html.contains("id=\"lumen-pdf-stream\""));
        assert!(html.contains("data-page=\"1\""));
        assert!(html.contains("data-page=\"2\""));
        assert!(html.contains("/pdf-page/"));
        let page1_url = format!("{PREVIEW_ORIGIN}/pdf-page/{}", {
            let needle = "/pdf-page/";
            let start = html.find(needle).unwrap() + needle.len();
            let tok_end = html[start..].find('/').unwrap();
            format!("{}/1", &html[start..start + tok_end])
        });
        let page2_url = page1_url.replace("/1", "/2");
        let page99_url = page1_url.replace("/1", "/99");
        let reg_arc = std::sync::Arc::new(std::sync::Mutex::new(reg));
        let p1 = crate::webview::resolve_virtual_request_lazy(&page1_url, None, &reg_arc);
        assert_eq!(p1.status, 200);
        assert!(p1.body.starts_with(b"\x89PNG\r\n\x1a\n"));
        let p2 = crate::webview::resolve_virtual_request_lazy(&page2_url, None, &reg_arc);
        assert_eq!(p2.status, 200);
        assert!(p2.body.starts_with(b"\x89PNG\r\n\x1a\n"));
        let p99 = crate::webview::resolve_virtual_request_lazy(&page99_url, None, &reg_arc);
        assert_eq!(p99.status, 404);
    }

    #[test]
    fn continuous_pdf_markup_preserves_csp_page_cards_and_lazy_urls() {
        let (body_html, extra_css, viewport_h) = build_continuous_pdf_markup(
            "pdf-abc123",
            "Budget Report.pdf",
            &[(850, 1100), (1100, 850), (850, 1100)],
            2,
            &[2, 3],
            "",
            true,
        );
        assert_eq!(viewport_h, 680);
        assert!(body_html.contains("id=\"lumen-pdf-stream\""));
        assert!(body_html.contains("data-total=\"3\""));
        assert!(body_html.contains("data-initial-page=\"2\""));
        assert!(!body_html.to_ascii_lowercase().contains(" style=\""));
        assert!(body_html.contains("data-page=\"1\""));
        assert!(body_html.contains("data-page=\"2\""));
        assert!(body_html.contains("data-page=\"3\""));
        assert!(body_html.contains(&format!(" src=\"{PREVIEW_ORIGIN}/pdf-page/pdf-abc123/2\"")));
        assert!(!body_html.contains(&format!(" src=\"{PREVIEW_ORIGIN}/pdf-page/pdf-abc123/1\"")));
        assert!(body_html.contains(&format!(
            "data-src=\"{PREVIEW_ORIGIN}/pdf-page/pdf-abc123/1\""
        )));
        assert!(extra_css.contains(".lumen-pdf-page-surface { aspect-ratio: 850 / 1100; }"));
        assert!(extra_css.contains(
            ".lumen-pdf-page-card[data-page=\"2\"] .lumen-pdf-page-surface { aspect-ratio: 1100 / 850; }"
        ));

        let script = continuous_pdf_script();
        assert!(script.contains("lumen-pdf-state"));
        assert!(script.contains("lumen-pdf-scroll-to"));
        assert!(script.contains("lumen-pdf-zoom"));
        assert!(script.contains("lumen-preview-key"));

        let (_, _, landscape_vh) = build_continuous_pdf_markup(
            "pdf-land1",
            "Invoice.pdf",
            &[(1200, 800)],
            1,
            &[1],
            "",
            true,
        );
        assert!(landscape_vh >= 520);
    }

    #[test]
    fn active_pdf_registry_parses_subpaths_and_enforces_lru_and_cleanup() {
        assert_eq!(
            parse_pdf_page_subpath("pdf-page/pdf-0123abcd/1"),
            Some(("pdf-0123abcd", 1))
        );
        assert_eq!(parse_pdf_page_subpath("pdf-page/pdf-0123abcd/0"), None);
        assert_eq!(parse_pdf_page_subpath("pdf-page/../1"), None);
        assert_eq!(parse_pdf_page_subpath("pdf-page/bad/1/2"), None);
        assert_eq!(parse_pdf_page_subpath("preview/img-1"), None);

        let mut reg = PreviewResourceRegistry::new();
        reg.set_active_pdf(
            "pdf-tok1".to_string(),
            PdfSourceBacking::Bytes(std::sync::Arc::new(b"%PDF-1.4".to_vec())),
            20,
            vec![(1, vec![1, 2, 3])],
        );
        assert_eq!(
            reg.lookup_pdf_page_or_source("pdf-tok1", 1),
            PdfPageLookup::Hit(vec![1, 2, 3])
        );
        assert!(matches!(
            reg.lookup_pdf_page_or_source("pdf-tok1", 2),
            PdfPageLookup::Miss(PdfSourceBacking::Bytes(_))
        ));
        assert_eq!(
            reg.lookup_pdf_page_or_source("pdf-tok1", 21),
            PdfPageLookup::NotFound
        );
        assert_eq!(
            reg.lookup_pdf_page_or_source("other", 1),
            PdfPageLookup::NotFound
        );

        for p in 2..=18 {
            reg.cache_pdf_page("pdf-tok1", p, vec![p as u8; 64]);
        }
        assert!(matches!(
            reg.lookup_pdf_page_or_source("pdf-tok1", 1),
            PdfPageLookup::Miss(_)
        ));
        assert_eq!(
            reg.lookup_pdf_page_or_source("pdf-tok1", 18),
            PdfPageLookup::Hit(vec![18u8; 64])
        );

        // Registering a non-PDF document automatically clears the active PDF session.
        let _ = wrap_and_register(
            "C:\\note.txt",
            "note.txt",
            "txt",
            "<pre>hi</pre>",
            "lumen-mode-code",
            "",
            None,
            None,
            Vec::new(),
            0,
            0,
            0,
            400,
            "en-US",
            &mut reg,
        );
        assert_eq!(
            reg.lookup_pdf_page_or_source("pdf-tok1", 18),
            PdfPageLookup::NotFound
        );
    }

    #[test]
    fn staged_registry_merge_and_cancellable_docx_truncation_work() {
        let mut shared = PreviewResourceRegistry::new();
        shared.set_active_pdf(
            "pdf-old".to_string(),
            PdfSourceBacking::Bytes(std::sync::Arc::new(b"%PDF-1.4".to_vec())),
            2,
            vec![(1, vec![1, 2, 3])],
        );

        // Merging a staged non-PDF registry transfers entries and clears stale active_pdf.
        let mut staged = PreviewResourceRegistry::new();
        let _ = wrap_and_register(
            "C:\\doc.docx",
            "doc.docx",
            "docx",
            "<p>hello</p>",
            "lumen-mode-word",
            "",
            None,
            None,
            Vec::new(),
            0,
            0,
            0,
            500,
            "zh-CN",
            &mut staged,
        );
        shared.merge_from(staged);
        assert_eq!(
            shared.lookup_pdf_page_or_source("pdf-old", 1),
            PdfPageLookup::NotFound
        );
        assert!(!shared.is_empty());

        // Cancellable render aborts immediately when generation is superseded.
        let temp = TempDirGuard::new("cancel-docx");
        let txt_path = temp.0.join("sample.txt");
        fs::write(&txt_path, "hello world").unwrap();
        let render_gen = AtomicU64::new(5);
        let mut staged2 = PreviewResourceRegistry::new();
        assert!(
            render_quicklook_preview_with_options_cancellable(
                &txt_path,
                None,
                &mut staged2,
                0,
                0,
                "zh-CN",
                None,
                Some((&render_gen, 4)),
            )
            .is_none()
        );
        assert!(staged2.is_empty());

        // Long DOCX XML truncates cleanly at MAX_DOCX_PREVIEW_HTML_BYTES with balanced table tags.
        let mut big_xml = String::from(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:tbl><w:tr><w:tc>"#,
        );
        let chunk = "这是一段用于测试超长文档预览截断保护的段落内容。".repeat(20);
        for _ in 0..800 {
            big_xml.push_str("<w:p><w:r><w:t>");
            big_xml.push_str(&chunk);
            big_xml.push_str("</w:t></w:r></w:p>");
        }
        big_xml.push_str("</w:tc></w:tr></w:tbl></w:body></w:document>");
        let mut no_media = |_: &str| -> Option<String> { None };
        let html = render_word_xml_to_html_cancellable(&big_xml, true, &mut no_media, &|| false)
            .expect("truncated docx html");
        assert!(html.contains("lumen-truncated-note"));
        assert!(html.contains("</tbody></table></div>"));
        assert!(html.len() < MAX_DOCX_PREVIEW_HTML_BYTES + 16 * 1024);

        // Mid-parse cancellation returns __cancelled__.
        let cancelled =
            render_word_xml_to_html_cancellable(&big_xml, true, &mut no_media, &|| true);
        assert_eq!(
            cancelled.as_deref().map_err(|s| s.as_str()),
            Err("__cancelled__")
        );
    }

    #[test]
    fn code_syntax_highlighting_preserves_search_marks_and_line_numbers() {
        let temp = TempDirGuard::new("syntax-hl");
        let rs_path = temp.0.join("sample.rs");
        fs::write(
            &rs_path,
            "/* block\n   comment */\nfn greet<'a>(name: &'a str) -> i32 {\n    // greet user\n    let msg = \"hello \\\"world\\\"\";\n    let count = 42;\n    count\n}\n",
        )
        .unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) =
            render_preview_with_options(&rs_path, Some("count"), &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready code preview");
        };
        assert_eq!(payload.match_count, 2);
        let html = doc_html(&reg, &payload);
        assert!(html.contains("--tok-kw:"));
        assert!(html.contains("--tok-str:"));
        assert!(html.contains("--tok-cmt:"));
        assert!(html.contains("--tok-num:"));
        assert!(html.contains("counter(line)"));
        assert!(html.contains("<span class=\"lumen-tok-kw\">fn</span>"));
        assert!(html.contains("<span class=\"lumen-tok-cmt\">/* block</span>"));
        assert!(html.contains("<span class=\"lumen-tok-cmt\">// greet user</span>"));
        assert!(html.contains(
            "<span class=\"lumen-tok-str\">&quot;hello \\&quot;world\\&quot;&quot;</span>"
        ));
        assert!(html.contains("<span class=\"lumen-tok-num\">42</span>"));
        // Lifetime 'a must NOT consume the rest of the line as an unclosed string.
        assert!(!html.contains("<span class=\"lumen-tok-str\">'a"));
        assert!(html.contains("<mark class=\"lumen-hit lumen-hit-active\">count</mark>"));
        assert!(html.contains("<mark class=\"lumen-hit\">count</mark>"));
    }

    #[test]
    fn quicklook_pptx_sorts_slides_numerically_and_rejects_doctype() {
        let temp = TempDirGuard::new("pptx-preview");
        let pptx_path = temp.0.join("deck.pptx");
        {
            let file = fs::File::create(&pptx_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("ppt/slides/slide10.xml", opts).unwrap();
            std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Tenth Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
            )
            .unwrap();
            zip.start_file("ppt/slides/slide2.xml", opts).unwrap();
            std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Second Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
            )
            .unwrap();
            zip.start_file("ppt/slides/slide1.xml", opts).unwrap();
            std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>First Slide &amp; Overview</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(payload) = render_quicklook_preview_with_options(
            &pptx_path,
            Some("Second"),
            &mut reg,
            0,
            0,
            "en-US",
            None,
        ) else {
            panic!("expected ready pptx preview");
        };
        assert_eq!(payload.format, "pptx");
        assert_eq!(payload.match_count, 1);
        let html = doc_html(&reg, &payload);
        let p1 = html.find("First Slide &amp; Overview").unwrap();
        let p2 = html.find("Second Slide").unwrap();
        let p10 = html.find("Tenth Slide").unwrap();
        assert!(p1 < p2 && p2 < p10, "slides must be sorted numerically");
        assert!(html.contains("Slide 2"));
        assert!(html.contains("Slide 10"));

        // Legacy unsupported_preview_reason still preserves Wave 1 compatibility for .pptx.
        assert!(unsupported_preview_reason(&pptx_path).is_some());
        assert!(unsupported_quicklook_preview_reason_localized(&pptx_path, "en-US").is_none());
    }

    #[test]
    fn quicklook_url_and_webloc_parse_safely_and_reject_unsafe_schemes() {
        let temp = TempDirGuard::new("link-preview");
        let url_file = temp.0.join("Docs.url");
        fs::write(
            &url_file,
            "[InternetShortcut]\r\nURL=https://example.com/docs?q=1\r\n",
        )
        .unwrap();

        let webloc_file = temp.0.join("Bookmark.webloc");
        fs::write(
            &webloc_file,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>URL</key><string>https://rust-lang.org/</string></dict></plist>"#,
        )
        .unwrap();

        let bad_url = temp.0.join("Evil.url");
        fs::write(&bad_url, "[InternetShortcut]\nURL=javascript:alert(1)\n").unwrap();

        let bin_webloc = temp.0.join("Bin.webloc");
        fs::write(&bin_webloc, b"bplist00\x00\x01\x02").unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(url_p) =
            render_quicklook_preview_with_options(&url_file, None, &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready .url preview");
        };
        assert_eq!(url_p.format, "url");
        let url_html = doc_html(&reg, &url_p);
        assert!(url_html.contains("example.com"));
        assert!(url_html.contains("https://example.com/docs?q=1"));
        assert!(url_html.contains("connect-src 'none'"));
        assert!(!url_html.contains("<a href="));

        let PreviewOutcome::Ready(webloc_p) = render_quicklook_preview_with_options(
            &webloc_file,
            None,
            &mut reg,
            0,
            0,
            "zh-CN",
            None,
        ) else {
            panic!("expected ready .webloc preview");
        };
        assert_eq!(webloc_p.format, "webloc");
        let webloc_html = doc_html(&reg, &webloc_p);
        assert!(webloc_html.contains("https://rust-lang.org/"));
        assert!(webloc_html.contains("已禁用网络请求"));

        assert!(matches!(
            render_quicklook_preview_with_options(&bad_url, None, &mut reg, 0, 0, "en-US", None),
            PreviewOutcome::Unavailable { .. }
        ));
        assert!(matches!(
            render_quicklook_preview_with_options(&bin_webloc, None, &mut reg, 0, 0, "en-US", None),
            PreviewOutcome::Unavailable { .. }
        ));
    }

    #[test]
    fn quicklook_folder_zip_and_media_renderers_enforce_limits_and_sorting() {
        let temp = TempDirGuard::new("folder-zip-media");

        // 1. Folder preview: folders-first sorting & 40-entry cap without reading child contents.
        let dir = temp.0.join("my.folder.v1");
        fs::create_dir_all(dir.join("zebra_dir")).unwrap();
        fs::create_dir_all(dir.join("alpha_dir")).unwrap();
        for idx in 0..45 {
            fs::write(dir.join(format!("file_{idx:02}.txt")), b"payload").unwrap();
        }
        let mut reg = PreviewResourceRegistry::new();
        let PreviewOutcome::Ready(folder_p) =
            render_quicklook_preview_with_options(&dir, None, &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready folder preview");
        };
        assert_eq!(folder_p.format, "folder");
        let folder_html = doc_html(&reg, &folder_p);
        let p_alpha_dir = folder_html.find("alpha_dir").unwrap();
        let p_zebra_dir = folder_html.find("zebra_dir").unwrap();
        let p_file00 = folder_html.find("file_00.txt").unwrap();
        assert!(p_alpha_dir < p_zebra_dir && p_zebra_dir < p_file00);
        assert!(folder_html.contains("Showing first 40 of 47 items"));
        assert!(!folder_html.contains("file_44.txt"));

        // 2. ZIP preview: up to 200 entries with truncation note.
        let zip_path = temp.0.join("bundle.zip");
        {
            let f = fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for idx in 0..205 {
                zip.start_file(format!("entry_{idx:03}.txt"), opts).unwrap();
                std::io::Write::write_all(&mut zip, b"abc").unwrap();
            }
            zip.finish().unwrap();
        }
        let PreviewOutcome::Ready(zip_p) =
            render_quicklook_preview_with_options(&zip_path, None, &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready zip preview");
        };
        assert_eq!(zip_p.format, "zip");
        let zip_html = doc_html(&reg, &zip_p);
        assert!(zip_html.contains("entry_000.txt"));
        assert!(zip_html.contains("entry_199.txt"));
        assert!(!zip_html.contains("entry_204.txt"));
        assert!(zip_html.contains("Showing first 200 of 205 entries"));

        // 3. Media preview: video/mp4 and audio/mpeg via PREVIEW_ORIGIN/media/<token>.
        let mp4_path = temp.0.join("clip.mp4");
        fs::write(
            &mp4_path,
            b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom",
        )
        .unwrap();
        let PreviewOutcome::Ready(mp4_p) =
            render_quicklook_preview_with_options(&mp4_path, None, &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready mp4 preview");
        };
        assert_eq!(mp4_p.format, "mp4");
        let mp4_html = doc_html(&reg, &mp4_p);
        assert!(mp4_html.contains("<video "));
        assert!(mp4_html.contains("controls"));
        assert!(mp4_html.contains(&format!("media-src {PREVIEW_ORIGIN};")));
        let media_prefix = format!("src=\"{PREVIEW_ORIGIN}/media/");
        let start = mp4_html.find(&media_prefix).expect("media url");
        let tok = mp4_html[start + media_prefix.len()..]
            .split('"')
            .next()
            .unwrap();
        let (mime, media_bytes) = reg.get(&format!("media/{tok}")).expect("media in registry");
        assert_eq!(mime, "video/mp4");
        assert!(media_bytes.starts_with(b"\x00\x00\x00\x18ftyp"));

        let mp3_path = temp.0.join("track.mp3");
        fs::write(&mp3_path, b"ID3\x03\x00\x00\x00\x00\x00\x00").unwrap();
        let PreviewOutcome::Ready(mp3_p) =
            render_quicklook_preview_with_options(&mp3_path, None, &mut reg, 0, 0, "en-US", None)
        else {
            panic!("expected ready mp3 preview");
        };
        assert_eq!(mp3_p.format, "mp3");
        let mp3_html = doc_html(&reg, &mp3_p);
        assert!(mp3_html.contains("<audio "));
        assert!(mp3_html.contains("controls"));

        // 4. QuickLook extension support vs legacy Wave 1 extension support.
        assert!(unsupported_quicklook_preview_reason_localized(&zip_path, "en-US").is_none());
        assert!(unsupported_quicklook_preview_reason_localized(&mp4_path, "en-US").is_none());
        assert!(
            unsupported_quicklook_preview_reason_localized(Path::new("movie.m4v"), "en-US")
                .is_none()
        );
        assert!(
            unsupported_quicklook_preview_reason_localized(Path::new("movie.mkv"), "en-US")
                .is_none()
        );
        assert!(unsupported_quicklook_preview_reason_localized(&dir, "en-US").is_none());
        assert!(
            unsupported_quicklook_preview_reason_localized(Path::new("disk.iso"), "en-US")
                .is_some()
        );
        let iso_path = temp.0.join("disk.iso");
        fs::write(&iso_path, b"not-for-text-preview").unwrap();
        assert!(matches!(
            render_quicklook_preview_with_options(&iso_path, None, &mut reg, 0, 0, "en-US", None),
            PreviewOutcome::Unavailable { .. }
        ));
        assert!(unsupported_preview_reason(&mp4_path).is_some());
        assert!(unsupported_preview_reason(&zip_path).is_some());
    }
}
