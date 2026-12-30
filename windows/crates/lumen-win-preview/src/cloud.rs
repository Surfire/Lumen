//! Zero-hydration cloud placeholder guards, safe resident file reads, and explicit user hydration.

#[cfg(target_os = "macos")]
use super::DARWIN_SF_DATALESS;
use super::formats::file_display_name;
use super::registry::{PreviewResourceRegistry, base_document_css, build_csp_meta};
use super::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
    FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT, HydrationEvent,
    IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_CLOUD_MASK, IO_REPARSE_TAG_ONEDRIVE, PreviewEligibility,
    PreviewOutcome, render_preview,
};
use lumen_preview::escape_html;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::Ordering;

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
pub fn is_path_cloud_placeholder_or_disallowed(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    metadata_is_cloud_placeholder_or_disallowed(path, &meta)
}

pub fn metadata_is_cloud_placeholder_or_disallowed(_path: &Path, meta: &fs::Metadata) -> bool {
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
            let Some((tag_attrs, tag)) = query_windows_attribute_tag(_path) else {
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

pub(super) fn is_zh_locale(locale: &str) -> bool {
    lumen_win_foundation::i18n::AppLocale::from_locale_str(locale)
        == lumen_win_foundation::i18n::AppLocale::ZhHans
}

#[inline]
pub(super) fn l10n<'a>(is_zh: bool, zh: &'a str, en: &'a str) -> &'a str {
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
    let html_lang = lumen_win_foundation::i18n::AppLocale::from_locale_str(locale).html_lang();
    let pill_suffix = lumen_win_foundation::i18n::pick(
        locale,
        "仅云端占位 · 零下载",
        "Cloud Placeholder · Zero Download",
    );
    let desc = lumen_win_foundation::i18n::pick(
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

pub enum ResidentRead {
    Bytes(Vec<u8>),
    Header { bytes: Vec<u8>, total_len: u64 },
    Placeholder { name: String, provider: String },
    Unavailable(String),
}

pub fn read_resident_bounded(path: &Path, max_bytes: usize) -> ResidentRead {
    read_resident_impl(path, max_bytes, false)
}

pub(super) fn verify_resident_header_only(path: &Path, header_bytes: usize) -> ResidentRead {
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

pub(super) fn localize_resident_reason(reason: String, is_zh: bool) -> String {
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

pub(super) fn read_bytes_or_outcome(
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
