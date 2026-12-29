//! Application and document icon extraction and embedding utilities.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

const MAX_CACHE_ENTRIES: usize = 2048;

/// Loads the embedded Win32 application icon resource (group ID `1`) at system small or large metrics.
#[cfg(windows)]
pub fn load_embedded_app_icon(
    small: bool,
) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    let dpi = unsafe { GetDpiForSystem() }.max(96);
    load_embedded_app_icon_for_dpi(small, dpi)
}

/// Loads the embedded Win32 application icon resource (group ID `1`) sized for `dpi`.
#[cfg(windows)]
pub fn load_embedded_app_icon_for_dpi(
    small: bool,
    dpi: u32,
) -> Option<windows::Win32::UI::WindowsAndMessaging::HICON> {
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON,
        SM_CYICON, SM_CYSMICON,
    };
    use windows::core::PCWSTR;

    let module = unsafe { GetModuleHandleW(None) }.ok()?;
    let (cx_metric, cy_metric, fallback_size) = if small {
        (SM_CXSMICON, SM_CYSMICON, 16)
    } else {
        (SM_CXICON, SM_CYICON, 32)
    };
    let effective_dpi = dpi.max(96);
    let mut cx = unsafe { GetSystemMetricsForDpi(cx_metric, effective_dpi) };
    let mut cy = unsafe { GetSystemMetricsForDpi(cy_metric, effective_dpi) };
    if cx <= 0 {
        cx = unsafe { GetSystemMetrics(cx_metric) }.max(fallback_size);
    }
    if cy <= 0 {
        cy = unsafe { GetSystemMetrics(cy_metric) }.max(fallback_size);
    }

    let handle = unsafe {
        LoadImageW(
            Some(HINSTANCE::from(module)),
            PCWSTR(std::ptr::without_provenance(1)),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR,
        )
    }
    .ok()?;
    if handle.is_invalid() {
        return None;
    }
    let hicon = HICON(handle.0);
    (!hicon.is_invalid()).then_some(hicon)
}

/// Verifies that both large and small embedded application icon resources can be loaded and destroyed cleanly.
#[cfg(windows)]
pub fn verify_embedded_app_icon() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};

    struct IconDropGuard(HICON);
    impl Drop for IconDropGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(self.0);
                }
            }
        }
    }

    let large = load_embedded_app_icon(false).map(IconDropGuard);
    let small = load_embedded_app_icon(true).map(IconDropGuard);
    large.is_some() && small.is_some()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum IconLookup {
    Dir,
    Extension(String),
    NoExtension,
    ResidentPerFile(String),
}

/// Thread-safe, zero-cloud-hydration cache for file and folder shell icons (`data:image/png;base64,...`).
#[derive(Debug, Default)]
pub struct FileIconCache {
    entries: Mutex<HashMap<String, Option<String>>>,
}

impl FileIconCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a previously cached icon data URI for `key` (`"__dir__"`, `".ext"`, or lowercase path).
    pub fn cached_icon(&self, key: &str) -> Option<String> {
        let normalized = normalize_cache_lookup_key(key);
        let guard = self.entries.lock().ok()?;
        guard.get(&normalized).and_then(|value| value.clone())
    }

    /// Returns a cached PNG `data:image/png;base64,...` icon for `path` without touching Win32 Shell APIs.
    pub fn cached_icon_for_path(
        &self,
        path: &str,
        is_dir: bool,
        is_placeholder: bool,
    ) -> Option<String> {
        let (key, _) = classify_icon_key(path, is_dir, is_placeholder);
        let guard = self.entries.lock().ok()?;
        guard.get(&key).and_then(|value| value.clone())
    }

    /// Returns `true` when `path`'s icon key is already present in cache (including negative misses).
    pub fn is_cached_for_path(&self, path: &str, is_dir: bool, is_placeholder: bool) -> bool {
        let (key, _) = classify_icon_key(path, is_dir, is_placeholder);
        self.entries
            .lock()
            .is_ok_and(|guard| guard.contains_key(&key))
    }

    /// Returns deduplicated normalized cache keys not yet present in cache.
    pub fn missing_icon_keys(&self, items: &[(&str, bool, bool)]) -> Vec<String> {
        let Ok(guard) = self.entries.lock() else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for &(path, is_dir, is_placeholder) in items {
            let (key, _) = classify_icon_key(path, is_dir, is_placeholder);
            if !guard.contains_key(&key) && !missing.contains(&key) {
                missing.push(key);
            }
        }
        missing
    }

    /// Returns a PNG `data:image/png;base64,...` icon for `path` without hydrating cloud-only files.
    pub fn icon_for_path(&self, path: &str, is_dir: bool, is_placeholder: bool) -> Option<String> {
        self.icon_for_path_with(path, is_dir, is_placeholder, |p, lookup| {
            extract_platform_icon(p, lookup)
        })
    }

    /// Returns a cacheable `https://lumen-local.invalid/icon/<key>` URL for `path` when cached,
    /// slashing base64 JSON IPC overhead while preserving zero cloud hydration.
    pub fn cached_icon_url_for_path(
        &self,
        path: &str,
        is_dir: bool,
        is_placeholder: bool,
        registry: &std::sync::Arc<std::sync::Mutex<crate::preview::PreviewResourceRegistry>>,
    ) -> Option<String> {
        let (key, _) = classify_icon_key(path, is_dir, is_placeholder);
        let uri = self.cached_icon_for_path(path, is_dir, is_placeholder)?;
        if let Ok(mut reg) = registry.lock()
            && let Some(url) = reg.register_icon_data_uri(&key, &uri)
        {
            return Some(url);
        }
        Some(uri)
    }

    /// Extracts (if needed) and registers `path`'s icon into `registry` as a virtual `PREVIEW_ORIGIN/icon/<key>` URL.
    pub fn icon_url_for_path(
        &self,
        path: &str,
        is_dir: bool,
        is_placeholder: bool,
        registry: &std::sync::Arc<std::sync::Mutex<crate::preview::PreviewResourceRegistry>>,
    ) -> Option<String> {
        let (key, _) = classify_icon_key(path, is_dir, is_placeholder);
        let uri = self.icon_for_path(path, is_dir, is_placeholder)?;
        if let Ok(mut reg) = registry.lock()
            && let Some(url) = reg.register_icon_data_uri(&key, &uri)
        {
            return Some(url);
        }
        Some(uri)
    }

    fn icon_for_path_with<F>(
        &self,
        path: &str,
        is_dir: bool,
        is_placeholder: bool,
        extractor: F,
    ) -> Option<String>
    where
        F: FnOnce(&str, &IconLookup) -> (Option<String>, bool),
    {
        let (key, lookup) = classify_icon_key(path, is_dir, is_placeholder);
        if let Ok(guard) = self.entries.lock()
            && let Some(cached) = guard.get(&key)
        {
            return cached.clone();
        }

        let (uri, cacheable) = extractor(path, &lookup);
        if cacheable && let Ok(mut guard) = self.entries.lock() {
            if guard.len() >= MAX_CACHE_ENTRIES && !guard.contains_key(&key) {
                // Keep lightweight extension/directory keys and drop unbounded per-file entries.
                guard.retain(|k, _| k == "__dir__" || k == "__file__" || k.starts_with('.'));
                if guard.len() >= MAX_CACHE_ENTRIES {
                    guard.clear();
                }
            }
            guard.insert(key, uri.clone());
        }
        uri
    }
}

fn normalize_cache_lookup_key(key: &str) -> String {
    key.trim().to_lowercase()
}

fn extract_lowercase_ext(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_end_matches(['\\', '/']);
    let file_name = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed);
    let ext = Path::new(file_name).extension()?.to_str()?;
    if ext.is_empty() {
        None
    } else {
        Some(format!(".{}", ext.to_lowercase()))
    }
}

fn is_per_file_icon_ext(ext: &str) -> bool {
    matches!(ext, ".exe" | ".lnk" | ".ico")
}

fn classify_icon_key(path: &str, is_dir: bool, is_placeholder: bool) -> (String, IconLookup) {
    if is_dir {
        return ("__dir__".to_string(), IconLookup::Dir);
    }
    match extract_lowercase_ext(path) {
        Some(ext) if !is_placeholder && is_per_file_icon_ext(&ext) => {
            (path.trim().to_lowercase(), IconLookup::ResidentPerFile(ext))
        }
        Some(ext) => (ext.clone(), IconLookup::Extension(ext)),
        None => ("__file__".to_string(), IconLookup::NoExtension),
    }
}

#[cfg(windows)]
fn extract_platform_icon(path: &str, lookup: &IconLookup) -> (Option<String>, bool) {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES,
    };
    use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
    use windows::Win32::UI::Shell::{
        SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
        SHGetFileInfoW, SHGetImageList, SHIL_EXTRALARGE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};
    use windows::core::PCWSTR;

    struct IconGuard(HICON);
    impl Drop for IconGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(self.0);
                }
            }
        }
    }

    fn shgfi_extralarge_icon(
        target: &str,
        attrs: FILE_FLAGS_AND_ATTRIBUTES,
        use_file_attrs: bool,
    ) -> Option<String> {
        let wide: Vec<u16> = std::ffi::OsStr::new(target)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut sfi = SHFILEINFOW::default();
        let mut flags = SHGFI_SYSICONINDEX | SHGFI_LARGEICON;
        if use_file_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
        }
        let res = unsafe {
            SHGetFileInfoW(
                PCWSTR::from_raw(wide.as_ptr()),
                attrs,
                Some(&mut sfi),
                size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if res == 0 || sfi.iIcon < 0 {
            return None;
        }
        let image_list: IImageList = unsafe { SHGetImageList(SHIL_EXTRALARGE as i32) }.ok()?;
        let hicon = unsafe { image_list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) }.ok()?;
        if hicon.is_invalid() {
            return None;
        }
        let _guard = IconGuard(hicon);
        crate::apps::hicon_to_png_data_uri(hicon)
    }

    fn shgfi_icon(
        target: &str,
        attrs: FILE_FLAGS_AND_ATTRIBUTES,
        use_file_attrs: bool,
    ) -> Option<String> {
        if let Some(uri) = shgfi_extralarge_icon(target, attrs, use_file_attrs) {
            return Some(uri);
        }
        let wide: Vec<u16> = std::ffi::OsStr::new(target)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut sfi = SHFILEINFOW::default();
        let mut flags = SHGFI_ICON | SHGFI_LARGEICON;
        if use_file_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
        }
        let res = unsafe {
            SHGetFileInfoW(
                PCWSTR::from_raw(wide.as_ptr()),
                attrs,
                Some(&mut sfi),
                size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if res == 0 || sfi.hIcon.is_invalid() {
            return None;
        }
        let _guard = IconGuard(sfi.hIcon);
        crate::apps::hicon_to_png_data_uri(sfi.hIcon)
    }

    match lookup {
        IconLookup::Dir => (shgfi_icon("folder", FILE_ATTRIBUTE_DIRECTORY, true), true),
        IconLookup::Extension(ext) => {
            let synthetic = format!("file{ext}");
            (shgfi_icon(&synthetic, FILE_ATTRIBUTE_NORMAL, true), true)
        }
        IconLookup::NoExtension => (shgfi_icon("file", FILE_ATTRIBUTE_NORMAL, true), true),
        IconLookup::ResidentPerFile(ext) => {
            if crate::preview::is_path_cloud_placeholder_or_disallowed(Path::new(path)) {
                let synthetic = format!("file{ext}");
                // Do not cache the attribute fallback under the resident per-file path key.
                (shgfi_icon(&synthetic, FILE_ATTRIBUTE_NORMAL, true), false)
            } else if let Some(uri) = crate::apps::extract_path_icon_data_uri(Path::new(path)) {
                (Some(uri), true)
            } else {
                (shgfi_icon(path, FILE_FLAGS_AND_ATTRIBUTES(0), false), true)
            }
        }
    }
}

#[cfg(not(windows))]
fn extract_platform_icon(_path: &str, _lookup: &IconLookup) -> (Option<String>, bool) {
    (None, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn normalizes_extensions_dirs_and_resident_executables_in_cache_keys() {
        assert_eq!(
            classify_icon_key(r"C:\Users\Alice\Documents", true, false),
            ("__dir__".to_string(), IconLookup::Dir)
        );
        assert_eq!(
            classify_icon_key(r"C:\OneDrive\SharedFolder", true, true),
            ("__dir__".to_string(), IconLookup::Dir)
        );
        assert_eq!(
            classify_icon_key(r"C:\Users\Alice\Q1-Report.PDF", false, false),
            (
                ".pdf".to_string(),
                IconLookup::Extension(".pdf".to_string())
            )
        );
        assert_eq!(
            classify_icon_key(r"C:\dir.with.dot\Makefile", false, false),
            ("__file__".to_string(), IconLookup::NoExtension)
        );
        assert_eq!(
            classify_icon_key(r"C:\Users\Alice\.gitignore", false, false),
            ("__file__".to_string(), IconLookup::NoExtension)
        );

        // Resident .exe/.lnk/.ico keys by lowercase full path; cloud placeholders stay keyed by extension.
        assert_eq!(
            classify_icon_key(r"C:\Apps\Tool.EXE", false, false),
            (
                r"c:\apps\tool.exe".to_string(),
                IconLookup::ResidentPerFile(".exe".to_string())
            )
        );
        assert_eq!(
            classify_icon_key(r"C:\OneDrive\Installer.EXE", false, true),
            (
                ".exe".to_string(),
                IconLookup::Extension(".exe".to_string())
            )
        );
        assert_eq!(
            classify_icon_key(r"C:\OneDrive\Shortcut.LNK", false, true),
            (
                ".lnk".to_string(),
                IconLookup::Extension(".lnk".to_string())
            )
        );
        assert_eq!(
            classify_icon_key(r"C:\OneDrive\App.ICO", false, true),
            (
                ".ico".to_string(),
                IconLookup::Extension(".ico".to_string())
            )
        );
    }

    #[test]
    fn cache_deduplicates_identical_extensions_and_separates_resident_executables() {
        let cache = FileIconCache::new();
        let calls = AtomicUsize::new(0);

        let first_pdf = cache.icon_for_path_with(r"C:\Docs\a.PDF", false, false, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            (Some("data:image/png;base64,PDF".to_string()), true)
        });
        let second_pdf = cache.icon_for_path_with(r"D:\Other\b.pdf", false, true, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            (
                Some("data:image/png;base64,SHOULD_NOT_RUN".to_string()),
                true,
            )
        });
        assert_eq!(first_pdf.as_deref(), Some("data:image/png;base64,PDF"));
        assert_eq!(second_pdf, first_pdf);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            cache.cached_icon(".PDF").as_deref(),
            Some("data:image/png;base64,PDF")
        );

        let dir_icon = cache.icon_for_path_with(r"C:\FolderA", true, true, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            (Some("data:image/png;base64,DIR".to_string()), true)
        });
        let dir_icon_2 = cache.icon_for_path_with(r"D:\FolderB", true, false, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            (Some("data:image/png;base64,OTHER".to_string()), true)
        });
        assert_eq!(dir_icon.as_deref(), Some("data:image/png;base64,DIR"));
        assert_eq!(dir_icon_2, dir_icon);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(
            cache.cached_icon("__dir__").as_deref(),
            Some("data:image/png;base64,DIR")
        );

        let exe_a = cache.icon_for_path_with(r"C:\Tools\alpha.exe", false, false, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            (Some("data:image/png;base64,ALPHA".to_string()), true)
        });
        let exe_b = cache.icon_for_path_with(r"C:\Tools\beta.exe", false, false, |_, _| {
            calls.fetch_add(1, Ordering::Relaxed);
            (Some("data:image/png;base64,BETA".to_string()), true)
        });
        assert_eq!(exe_a.as_deref(), Some("data:image/png;base64,ALPHA"));
        assert_eq!(exe_b.as_deref(), Some("data:image/png;base64,BETA"));
        assert_eq!(calls.load(Ordering::Relaxed), 4);
        assert_eq!(
            cache
                .cached_icon_for_path(r"C:\Tools\ALPHA.EXE", false, false)
                .as_deref(),
            Some("data:image/png;base64,ALPHA")
        );
        assert!(cache.is_cached_for_path(r"C:\Tools\alpha.exe", false, false));
        assert!(!cache.is_cached_for_path(r"C:\Docs\notes.md", false, false));
        assert_eq!(
            cache.missing_icon_keys(&[
                (r"C:\Docs\a.pdf", false, false),
                (r"C:\Docs\notes.md", false, false),
                (r"D:\Other\readme.MD", false, false),
            ]),
            vec![".md".to_string()]
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_extracts_attribute_icons_for_dirs_and_placeholders() {
        let cache = FileIconCache::new();
        let dir_uri = cache.icon_for_path(r"C:\NonExistent\OneDriveDir", true, true);
        let pdf_uri = cache.icon_for_path(r"C:\NonExistent\CloudDoc.pdf", false, true);
        assert!(
            dir_uri
                .as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        );
        assert!(
            pdf_uri
                .as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
        );
    }
}
