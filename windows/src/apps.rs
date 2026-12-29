//! Installed Windows application discovery, matching catalog, and PNG icon cache.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const ICON_CACHE_CAPACITY: usize = 64;

/// Discovered Windows application or Start Menu shortcut entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub launch_path: PathBuf,
    pub subtitle: String,
    pub keywords: Vec<String>,
    pub icon_data_uri: Option<String>,
    pub is_uwp: bool,
}

#[derive(Clone, Debug)]
struct IndexedApp {
    normalized_name: String,
    searchable: Vec<String>,
}

#[derive(Debug, Default)]
struct IconCache {
    order: VecDeque<(String, Option<String>)>,
}

impl IconCache {
    fn get(&mut self, id: &str) -> Option<Option<String>> {
        let pos = self.order.iter().position(|(key, _)| key == id)?;
        let entry = self.order.remove(pos)?;
        let result = entry.1.clone();
        self.order.push_back(entry);
        Some(result)
    }

    fn peek(&self, id: &str) -> Option<Option<String>> {
        self.order
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, val)| val.clone())
    }

    fn insert(&mut self, id: String, value: Option<String>) {
        if let Some(pos) = self.order.iter().position(|(key, _)| key == &id) {
            self.order.remove(pos);
        } else if self.order.len() >= ICON_CACHE_CAPACITY {
            self.order.pop_front();
        }
        self.order.push_back((id, value));
    }
}

/// In-memory catalog of installed desktop and packaged applications.
#[derive(Clone, Debug, Default)]
pub struct AppCatalog {
    entries: Vec<AppEntry>,
    indexed: Vec<IndexedApp>,
    icon_cache: Arc<Mutex<IconCache>>,
}

impl AppCatalog {
    pub fn new(entries: Vec<AppEntry>) -> Self {
        let indexed = entries.iter().map(index_entry).collect();
        Self {
            entries,
            indexed,
            icon_cache: Arc::new(Mutex::new(IconCache::default())),
        }
    }

    /// Discovers Start Menu shortcuts and `shell:AppsFolder` UWP/Store apps on Windows.
    pub fn discover() -> Self {
        #[cfg(windows)]
        {
            Self::new(windows_impl::discover_all())
        }
        #[cfg(not(windows))]
        {
            Self::default()
        }
    }

    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
    }

    /// Pure in-memory keystroke search returning top `limit` matching applications.
    pub fn search(&self, query: &str, limit: usize) -> Vec<&AppEntry> {
        self.search_scored(query, limit)
            .into_iter()
            .map(|(entry, _)| entry)
            .collect()
    }

    /// Returns matched applications with their match score for unified search ranking.
    pub fn search_scored(&self, query: &str, limit: usize) -> Vec<(&AppEntry, i32)> {
        if limit == 0 || query.len() > 128 || query.contains('/') || query.contains('\\') {
            return Vec::new();
        }
        let term = normalize_text(query);
        if term.is_empty() {
            return Vec::new();
        }

        let mut scored: Vec<(&AppEntry, i32)> = self
            .entries
            .iter()
            .zip(self.indexed.iter())
            .filter_map(|(entry, idx)| {
                let score = score_entry(&term, idx);
                (score > 0).then_some((entry, score))
            })
            .collect();

        scored.sort_by(|(a_entry, a_score), (b_entry, b_score)| {
            b_score
                .cmp(a_score)
                .then_with(|| a_entry.name.len().cmp(&b_entry.name.len()))
                .then_with(|| a_entry.id.cmp(&b_entry.id))
        });
        scored.truncate(limit);
        scored
    }

    /// Returns a cached icon data URI without touching Win32 Shell APIs.
    pub fn cached_icon(&self, id: &str) -> Option<String> {
        if let Some(entry) = self.entries.iter().find(|e| e.id == id)
            && let Some(uri) = &entry.icon_data_uri
        {
            return Some(uri.clone());
        }
        let guard = self.icon_cache.lock().ok()?;
        guard.peek(id).flatten()
    }

    /// Returns a cached virtual `PREVIEW_ORIGIN/icon/<key>` URL (falling back to data URI)
    /// without touching Win32 Shell APIs.
    pub fn cached_icon_url(
        &self,
        id: &str,
        registry: &std::sync::Arc<std::sync::Mutex<crate::preview::PreviewResourceRegistry>>,
    ) -> Option<String> {
        let uri = self.cached_icon(id)?;
        if let Ok(mut reg) = registry.lock()
            && let Some(url) = reg.register_icon_data_uri(id, &uri)
        {
            return Some(url);
        }
        Some(uri)
    }

    /// Resolves and registers `entry`'s icon PNG in `registry`, returning a cacheable
    /// `PREVIEW_ORIGIN/icon/<key>` URL (falling back to data URI if decoding fails).
    pub fn icon_url_for(
        &self,
        entry: &AppEntry,
        registry: &std::sync::Arc<std::sync::Mutex<crate::preview::PreviewResourceRegistry>>,
    ) -> Option<String> {
        let uri = self.icon_for(entry)?;
        if let Ok(mut reg) = registry.lock()
            && let Some(url) = reg.register_icon_data_uri(&entry.id, &uri)
        {
            return Some(url);
        }
        Some(uri)
    }

    /// Resolves and caches a PNG `data:image/png;base64,...` icon URI for `entry`.
    pub fn icon_for(&self, entry: &AppEntry) -> Option<String> {
        if let Some(uri) = &entry.icon_data_uri {
            return Some(uri.clone());
        }
        if let Ok(mut guard) = self.icon_cache.lock()
            && let Some(cached) = guard.get(&entry.id)
        {
            return cached;
        }

        let extracted = extract_icon_uri(entry);
        if let Ok(mut guard) = self.icon_cache.lock() {
            guard.insert(entry.id.clone(), extracted.clone());
        }
        extracted
    }
}

#[cfg(windows)]
pub(crate) fn hicon_to_png_data_uri(
    hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
) -> Option<String> {
    windows_impl::hicon_to_png_data_uri(hicon)
}

#[cfg(windows)]
pub(crate) fn extract_path_icon_data_uri(path: &std::path::Path) -> Option<String> {
    windows_impl::extract_path_icon_data_uri(path)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn strip_apps_folder_prefix(target: &str) -> Option<&str> {
    const PREFIX: &str = "shell:AppsFolder\\";
    if target.len() > PREFIX.len() && target[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        let aumid = target[PREFIX.len()..].trim();
        if !aumid.is_empty() {
            return Some(aumid);
        }
    }
    None
}

fn extract_icon_uri(entry: &AppEntry) -> Option<String> {
    #[cfg(windows)]
    {
        windows_impl::extract_icon_data_uri(entry)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        None
    }
}

fn index_entry(entry: &AppEntry) -> IndexedApp {
    let normalized_name = normalize_text(&entry.name);
    let mut raw_aliases = Vec::new();
    raw_aliases.push(entry.name.clone());
    raw_aliases.extend(entry.keywords.iter().cloned());
    raw_aliases.extend(initials_aliases(&entry.name));
    let (full_pinyin, pinyin_initials) = lumen::pinyin_keys(&entry.name);
    if !full_pinyin.is_empty() {
        raw_aliases.push(full_pinyin);
    }
    if !pinyin_initials.is_empty() {
        raw_aliases.push(pinyin_initials);
    }

    let mut candidate_keys = vec![normalized_name.clone()];
    for kw in &entry.keywords {
        let norm_kw = normalize_text(kw);
        if !norm_kw.is_empty() {
            candidate_keys.push(norm_kw);
        }
    }
    for key in &candidate_keys {
        for alias in curated_aliases_for(key) {
            raw_aliases.push((*alias).to_string());
        }
    }

    let mut searchable = Vec::new();
    for raw in raw_aliases {
        let norm = normalize_text(&raw);
        if !norm.is_empty() && !searchable.contains(&norm) {
            searchable.push(norm);
        }
    }

    IndexedApp {
        normalized_name,
        searchable,
    }
}

pub(crate) fn normalize_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        let mapped = match ch {
            '\u{3000}' => ' ',
            '\u{FF01}'..='\u{FF5E}' => (ch as u32 - 0xFF01 + 0x21) as u8 as char,
            other => other,
        };
        if mapped.is_alphanumeric() {
            for lower in mapped.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}

pub(crate) fn initials_aliases(value: &str) -> Vec<String> {
    let words: Vec<&str> = value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut result = Vec::new();

    if words.len() >= 2 {
        let word_initials: String = words
            .iter()
            .filter_map(|w| w.chars().next())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if word_initials.len() >= 2 {
            result.push(word_initials);
        }
    }

    let mut camel = String::new();
    for word in words {
        let mut chars = word.chars();
        let Some(first) = chars.next() else {
            continue;
        };
        camel.push(first.to_ascii_lowercase());
        let mut prev = first;
        for ch in chars {
            if prev.is_ascii_lowercase() && ch.is_ascii_uppercase() {
                camel.push(ch.to_ascii_lowercase());
            }
            prev = ch;
        }
    }
    if camel.len() >= 2 && !result.contains(&camel) {
        result.push(camel);
    }
    result
}

fn curated_aliases_for(normalized: &str) -> &'static [&'static str] {
    match normalized {
        "terminal" | "windowsterminal" | "wt" | "终端" => {
            &["终端", "命令行", "terminal", "wt", "zhongduan", "zd"]
        }
        "powershell" | "windowspowershell" => &["终端", "命令行", "powershell", "ps"],
        "commandprompt" | "cmd" | "命令提示符" => {
            &["命令提示符", "命令行", "终端", "cmd", "minglingtishifu"]
        }
        "settings" | "systemsettings" | "设置" => &[
            "设置",
            "系统设置",
            "settings",
            "prefs",
            "sys",
            "shezhi",
            "sz",
        ],
        "calculator" | "计算器" => &["计算器", "calculator", "calc", "jisuanqi", "jsq"],
        "notepad" | "记事本" => &["记事本", "notepad", "jishiben", "jsb"],
        "explorer" | "fileexplorer" | "windows资源管理器" | "文件资源管理器" | "资源管理器" => {
            &[
                "资源管理器",
                "文件资源管理器",
                "文件管理器",
                "explorer",
                "files",
                "ziyuanguanliqi",
                "zyglq",
            ]
        }
        "paint" | "mspaint" | "画图" => &["画图", "paint", "mspaint", "huatu", "ht"],
        "taskmanager" | "任务管理器" => &[
            "任务管理器",
            "taskmgr",
            "task manager",
            "renwuguanliqi",
            "rwglq",
        ],
        "controlpanel" | "控制面板" => &["控制面板", "control", "kongzhimianban", "kzmb"],
        "microsoftstore" | "store" | "应用商店" => {
            &["应用商店", "商店", "store", "yingyongshangdian"]
        }
        "snippingtool" | "截图工具" | "截图和草图" => {
            &["截图工具", "截图", "snip", "jietu"]
        }
        "visualstudiocode" | "vscode" => &["code", "vscode", "vs code", "vsc"],
        "microsoftedge" | "edge" => &["edge", "浏览器", "liulanqi"],
        "googlechrome" | "chrome" => &["chrome", "谷歌浏览器", "浏览器"],
        "firefox" | "mozillafirefox" => &["firefox", "火狐", "火狐浏览器"],
        "wechat" | "微信" => &["微信", "wechat", "wx", "weixin"],
        "photoshop" | "adobephotoshop" => &["ps", "photoshop"],
        _ if normalized.contains("terminal") => &["终端", "term", "zhongduan"],
        _ if normalized.contains("settings") => &["设置", "系统设置", "shezhi"],
        _ if normalized.contains("calculator") => &["计算器", "calc", "jsq"],
        _ if normalized.contains("notepad") => &["记事本", "jsb"],
        _ if normalized.contains("explorer") => &["资源管理器", "文件管理器"],
        _ if normalized.contains("taskmanager") => &["任务管理器", "taskmgr"],
        _ if normalized.contains("paint") => &["画图"],
        _ => &[],
    }
}

fn score_entry(term: &str, idx: &IndexedApp) -> i32 {
    if idx.normalized_name == term {
        return 110;
    }
    let term_chars = term.chars().count();
    if term_chars == 1 && idx.normalized_name.starts_with(term) {
        return 86;
    }

    let mut best = 0;
    for (i, candidate) in idx.searchable.iter().enumerate() {
        let is_primary = i == 0;
        let score = score_candidate(term, term_chars, candidate, is_primary);
        if score > best {
            best = score;
        }
    }
    best
}

pub(crate) fn score_candidate(
    term: &str,
    term_chars: usize,
    candidate: &str,
    is_primary: bool,
) -> i32 {
    if candidate == term {
        return if is_primary { 110 } else { 100 };
    }
    if candidate.starts_with(term) {
        if term_chars == 1 {
            return if is_primary { 86 } else { 82 };
        }
        return if is_primary { 94 } else { 90 };
    }
    if term_chars < 2 {
        return 0;
    }
    if candidate.contains(term) {
        return if is_primary { 80 } else { 74 };
    }

    let mut term_iter = term.chars().peekable();
    let mut gaps = 0i32;
    let first_matches = candidate.chars().next() == term.chars().next();

    for ch in candidate.chars() {
        if term_iter.peek() == Some(&ch) {
            term_iter.next();
            if term_iter.peek().is_none() {
                if is_primary && first_matches {
                    return (88 - gaps).max(82);
                }
                return (42 - gaps).max(26);
            }
        } else {
            gaps += 1;
        }
    }
    0
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn should_skip_app_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    [
        "uninstall",
        "uninst",
        "readme",
        "read me",
        "release notes",
        "documentation",
        "manual",
        "license",
        "online help",
        "help center",
        "getting started",
        "visit ",
    ]
    .iter()
    .any(|noise| lower.contains(noise))
        || name.contains("卸载")
}

/// Encodes top-down RGBA8 pixel bytes into a valid uncompressed DEFLATE PNG.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || width > 512 || height > 512 {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(4)?;
    let expected = row_bytes.checked_mul(height as usize)?;
    if rgba.len() != expected {
        return None;
    }

    let raw_len = height as usize * (1 + row_bytes);
    let mut scanlines = Vec::with_capacity(raw_len);
    for row in rgba.chunks_exact(row_bytes) {
        scanlines.push(0u8); // PNG filter type 0 (None)
        scanlines.extend_from_slice(row);
    }

    let mut zlib = Vec::with_capacity(scanlines.len() + 32);
    // Zlib header: CM=8 (deflate), CINFO=7 (32K window), FCHECK makes header % 31 == 0.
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
    zlib.extend_from_slice(&adler32(&scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type: RGBA
    ihdr[10] = 0;
    ihdr[11] = 0;
    ihdr[12] = 0;
    push_png_chunk(&mut png, *b"IHDR", &ihdr);
    push_png_chunk(&mut png, *b"IDAT", &zlib);
    push_png_chunk(&mut png, *b"IEND", &[]);
    Some(png)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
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

fn push_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xFFFF_FFFF, &kind);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(crc ^ 0xFFFF_FFFF).to_be_bytes());
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &byte in data {
        s1 = (s1 + byte as u32) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

#[cfg(windows)]
mod windows_impl {
    use super::{
        AppEntry, base64_encode, encode_rgba_png, normalize_text, should_skip_app_name,
        strip_apps_folder_prefix,
    };
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::fs;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use windows::Win32::Foundation::{HWND, S_FALSE, S_OK, SIZE};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        FOLDERID_AppsFolder, IEnumIDList, ILFree, IShellFolder, IShellItem, IShellItemImageFactory,
        KF_FLAG_DEFAULT, SHBindToObject, SHCONTF_FOLDERS, SHCONTF_NONFOLDERS,
        SHCreateItemFromParsingName, SHCreateItemInKnownFolder, SHCreateItemWithParent,
        SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetDesktopFolder, SHGetFileInfoW,
        SHGetKnownFolderIDList, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
        SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
    use windows_core::{Interface, PCWSTR, PWSTR};

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    const CLOUD_PLACEHOLDER_MASK: u32 = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

    struct CoInitGuard {
        should_uninit: bool,
    }

    impl CoInitGuard {
        fn apartment() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let should_uninit = hr == S_OK || hr == S_FALSE;
            Self { should_uninit }
        }
    }

    impl Drop for CoInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct PidlGuard(*mut ITEMIDLIST);

    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ILFree(Some(self.0)) };
            }
        }
    }

    struct PwstrGuard(PWSTR);

    impl Drop for PwstrGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.0.cast())) };
            }
        }
    }

    struct DcGuard(HDC);

    impl Drop for DcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe { _ = DeleteDC(self.0) };
            }
        }
    }

    struct GdiObjGuard(HGDIOBJ);

    impl Drop for GdiObjGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe { _ = DeleteObject(self.0) };
            }
        }
    }

    struct IconGuard(HICON);

    impl Drop for IconGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe { _ = DestroyIcon(self.0) };
            }
        }
    }

    pub fn discover_all() -> Vec<AppEntry> {
        let mut entries = Vec::new();
        let mut seen_names = HashSet::new();
        let mut seen_paths = HashSet::new();

        for (root, source_label) in start_menu_roots() {
            collect_start_menu(
                &root,
                &root,
                source_label,
                0,
                &mut entries,
                &mut seen_names,
                &mut seen_paths,
            );
        }

        collect_apps_folder(&mut entries, &mut seen_names, &mut seen_paths);

        entries.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        entries
    }

    fn start_menu_roots() -> Vec<(PathBuf, &'static str)> {
        let mut roots = Vec::new();
        if let Some(program_data) = std::env::var_os("ProgramData").filter(|v| !v.is_empty()) {
            roots.push((
                PathBuf::from(program_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
                "Start Menu",
            ));
        }
        if let Some(app_data) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            roots.push((
                PathBuf::from(app_data)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
                "User Start Menu",
            ));
        }
        roots
    }

    fn collect_start_menu(
        root: &Path,
        dir: &Path,
        source_label: &str,
        depth: usize,
        entries: &mut Vec<AppEntry>,
        seen_names: &mut HashSet<String>,
        seen_paths: &mut HashSet<String>,
    ) {
        if depth > 6 {
            return;
        }
        let Ok(meta) = fs::symlink_metadata(dir) else {
            return;
        };
        let attrs = meta.file_attributes();
        if !meta.is_dir()
            || (attrs & CLOUD_PLACEHOLDER_MASK) != 0
            || (depth > 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
        {
            return;
        }

        let Ok(read_dir) = fs::read_dir(dir) else {
            return;
        };

        let mut children: Vec<PathBuf> =
            read_dir.filter_map(|r| r.ok().map(|e| e.path())).collect();
        children.sort();

        for path in children {
            let Ok(child_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            let child_attrs = child_meta.file_attributes();
            if (child_attrs & CLOUD_PLACEHOLDER_MASK) != 0 {
                continue;
            }
            if child_meta.is_dir() {
                let is_dot = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('.'));
                if !is_dot && (child_attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
                    collect_start_menu(
                        root,
                        &path,
                        source_label,
                        depth + 1,
                        entries,
                        seen_names,
                        seen_paths,
                    );
                }
                continue;
            }

            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !ext.eq_ignore_ascii_case("lnk") && !ext.eq_ignore_ascii_case("appref-ms") {
                continue;
            }
            let Some(stem) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if should_skip_app_name(stem) {
                continue;
            }

            let path_key = path.to_string_lossy().to_ascii_lowercase();
            let name_key = normalize_text(stem);
            if name_key.is_empty() || seen_paths.contains(&path_key) {
                continue;
            }
            seen_paths.insert(path_key.clone());
            seen_names.insert(name_key);

            let subfolder = path
                .parent()
                .and_then(|p| p.strip_prefix(root).ok())
                .map(|rel| rel.to_string_lossy().trim().to_string())
                .filter(|s| !s.is_empty());
            let mut keywords = Vec::new();
            if let Some(sub) = &subfolder {
                keywords.push(sub.clone());
            }
            let subtitle = match subfolder {
                Some(sub) => format!("{source_label} · {sub}"),
                None => source_label.to_string(),
            };

            entries.push(AppEntry {
                id: format!("app:lnk:{path_key}"),
                name: stem.to_string(),
                launch_path: path,
                subtitle,
                keywords,
                icon_data_uri: None,
                is_uwp: false,
            });
        }
    }

    fn collect_apps_folder(
        entries: &mut Vec<AppEntry>,
        seen_names: &mut HashSet<String>,
        seen_paths: &mut HashSet<String>,
    ) {
        let _co = CoInitGuard::apartment();
        let Ok(folder_pidl_raw) =
            (unsafe { SHGetKnownFolderIDList(&FOLDERID_AppsFolder, 0, None) })
        else {
            return;
        };
        let folder_pidl = PidlGuard(folder_pidl_raw);

        let Ok(desktop) = (unsafe { SHGetDesktopFolder() }) else {
            return;
        };
        let Ok(apps_folder): Result<IShellFolder, _> =
            (unsafe { SHBindToObject(&desktop, folder_pidl.0, None::<&IBindCtx>) })
        else {
            return;
        };

        let mut enum_opt: Option<IEnumIDList> = None;
        let hr = unsafe {
            apps_folder.EnumObjects(
                HWND::default(),
                (SHCONTF_NONFOLDERS.0 | SHCONTF_FOLDERS.0) as u32,
                &mut enum_opt,
            )
        };
        if hr.is_err() {
            return;
        }
        let Some(enum_ids) = enum_opt else {
            return;
        };

        loop {
            let mut child_raw: [*mut ITEMIDLIST; 1] = [core::ptr::null_mut()];
            let mut fetched = 0u32;
            let next_hr = unsafe { enum_ids.Next(&mut child_raw, Some(&mut fetched)) };
            if next_hr != S_OK || fetched == 0 || child_raw[0].is_null() {
                break;
            }
            let child_pidl = PidlGuard(child_raw[0]);

            let Ok(item): Result<IShellItem, _> =
                (unsafe { SHCreateItemWithParent(None, &apps_folder, child_pidl.0) })
            else {
                continue;
            };

            let Some(name) = read_shell_item_name(&item, SIGDN_NORMALDISPLAY) else {
                continue;
            };
            let name = name.trim().to_string();
            if should_skip_app_name(&name) {
                continue;
            }
            let Some(parsing) = read_shell_item_name(&item, SIGDN_DESKTOPABSOLUTEPARSING) else {
                continue;
            };
            let parsing = parsing.trim().to_string();
            if parsing.is_empty() {
                continue;
            }

            let is_shell_uri = parsing.len() >= 6 && parsing[..6].eq_ignore_ascii_case("shell:");
            let is_fs_path = is_windows_filesystem_path(&parsing);
            let (launch_target, is_uwp) = if is_shell_uri {
                (parsing.clone(), true)
            } else if is_fs_path {
                (parsing.clone(), false)
            } else {
                (format!(r"shell:AppsFolder\{parsing}"), true)
            };

            let name_key = normalize_text(&name);
            let target_key = launch_target.to_ascii_lowercase();
            if name_key.is_empty()
                || seen_names.contains(&name_key)
                || seen_paths.contains(&target_key)
            {
                continue;
            }
            seen_names.insert(name_key);
            seen_paths.insert(target_key.clone());

            let subtitle = if is_uwp {
                "Windows App".to_string()
            } else {
                "Installed App".to_string()
            };

            entries.push(AppEntry {
                id: format!("app:appsfolder:{target_key}"),
                name,
                launch_path: PathBuf::from(&launch_target),
                subtitle,
                keywords: vec![parsing],
                icon_data_uri: None,
                is_uwp,
            });
        }
    }

    fn read_shell_item_name(
        item: &IShellItem,
        kind: windows::Win32::UI::Shell::SIGDN,
    ) -> Option<String> {
        let pwstr = unsafe { item.GetDisplayName(kind) }.ok()?;
        let _guard = PwstrGuard(pwstr);
        if pwstr.is_null() {
            return None;
        }
        unsafe { pwstr.to_string() }.ok()
    }

    fn is_windows_filesystem_path(s: &str) -> bool {
        let bytes = s.as_bytes();
        (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/'))
            || s.starts_with(r"\\")
    }

    fn extract_shell_item_icon_uri(item: &IShellItem) -> Option<String> {
        let factory = item.cast::<IShellItemImageFactory>().ok()?;
        let hbm = unsafe {
            factory.GetImage(
                SIZE { cx: 64, cy: 64 },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
        }
        .ok()?;
        let _bm_guard = GdiObjGuard(HGDIOBJ::from(hbm));
        let (w, h, rgba) = hbitmap_to_rgba(hbm, None)?;
        let png = encode_rgba_png(w, h, &rgba)?;
        Some(format!("data:image/png;base64,{}", base64_encode(&png)))
    }

    pub fn hicon_to_png_data_uri(hicon: HICON) -> Option<String> {
        if hicon.is_invalid() {
            return None;
        }
        let (w, h, rgba) = hicon_to_rgba(hicon)?;
        let png = encode_rgba_png(w, h, &rgba)?;
        Some(format!("data:image/png;base64,{}", base64_encode(&png)))
    }

    pub fn extract_path_icon_data_uri(path: &Path) -> Option<String> {
        let _co = CoInitGuard::apartment();
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let item = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItem>(
                PCWSTR::from_raw(wide.as_ptr()),
                None::<&IBindCtx>,
            )
        }
        .ok()?;
        extract_shell_item_icon_uri(&item)
    }

    pub fn extract_icon_data_uri(entry: &AppEntry) -> Option<String> {
        let target_str = entry.launch_path.to_string_lossy();
        if target_str.is_empty() {
            return None;
        }

        let is_shell_target = entry.is_uwp
            || (target_str.len() >= 6 && target_str[..6].eq_ignore_ascii_case("shell:"));
        if !is_shell_target {
            let meta = fs::symlink_metadata(&entry.launch_path).ok()?;
            if (meta.file_attributes() & CLOUD_PLACEHOLDER_MASK) != 0 {
                return None;
            }
        }

        let _co = CoInitGuard::apartment();
        if is_shell_target && let Some(aumid) = strip_apps_folder_prefix(&target_str) {
            let aumid_w: Vec<u16> = aumid.encode_utf16().chain(std::iter::once(0)).collect();
            if let Ok(item) = unsafe {
                SHCreateItemInKnownFolder::<_, IShellItem>(
                    &FOLDERID_AppsFolder,
                    KF_FLAG_DEFAULT,
                    PCWSTR::from_raw(aumid_w.as_ptr()),
                )
            } && let Some(uri) = extract_shell_item_icon_uri(&item)
            {
                return Some(uri);
            }
        }

        let wide: Vec<u16> = entry
            .launch_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        if let Ok(item) = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItem>(
                PCWSTR::from_raw(wide.as_ptr()),
                None::<&IBindCtx>,
            )
        } && let Some(uri) = extract_shell_item_icon_uri(&item)
        {
            return Some(uri);
        }

        if !is_shell_target {
            let mut sfi = SHFILEINFOW::default();
            let res = unsafe {
                SHGetFileInfoW(
                    PCWSTR::from_raw(wide.as_ptr()),
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    Some(&mut sfi),
                    size_of::<SHFILEINFOW>() as u32,
                    SHGFI_ICON | SHGFI_LARGEICON,
                )
            };
            if res != 0 && !sfi.hIcon.is_invalid() {
                let _icon_guard = IconGuard(sfi.hIcon);
                if let Some(uri) = hicon_to_png_data_uri(sfi.hIcon) {
                    return Some(uri);
                }
            }
        }

        None
    }

    fn hicon_to_rgba(hicon: HICON) -> Option<(u32, u32, Vec<u8>)> {
        let mut info = ICONINFO::default();
        unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
        let _mask_guard = GdiObjGuard(HGDIOBJ::from(info.hbmMask));
        let _color_guard = GdiObjGuard(HGDIOBJ::from(info.hbmColor));

        if !info.hbmColor.is_invalid() {
            let mask = (!info.hbmMask.is_invalid()).then_some(info.hbmMask);
            return hbitmap_to_rgba(info.hbmColor, mask);
        }
        None
    }

    fn hbitmap_to_rgba(hbm: HBITMAP, mask_opt: Option<HBITMAP>) -> Option<(u32, u32, Vec<u8>)> {
        let mut bmp = BITMAP::default();
        let got = unsafe {
            GetObjectW(
                HGDIOBJ::from(hbm),
                size_of::<BITMAP>() as i32,
                Some((&mut bmp as *mut BITMAP).cast::<c_void>()),
            )
        };
        if got == 0
            || bmp.bmWidth <= 0
            || bmp.bmHeight <= 0
            || bmp.bmWidth > 256
            || bmp.bmHeight > 256
        {
            return None;
        }
        let width = bmp.bmWidth as u32;
        let height = bmp.bmHeight as u32;

        let hdc = DcGuard(unsafe { CreateCompatibleDC(None) });
        if hdc.0.is_invalid() {
            return None;
        }

        let mut bgra = read_dib_bgra(hdc.0, hbm, width, height)?;
        let (bgra_pixels, _) = bgra.as_chunks_mut::<4>();
        let has_alpha = bgra_pixels.iter().any(|px| px[3] != 0);
        if !has_alpha {
            if let Some(mask_bm) = mask_opt
                && let Some(mask_bgra) = read_dib_bgra(hdc.0, mask_bm, width, height)
            {
                let (mask_pixels, _) = mask_bgra.as_chunks::<4>();
                for (px, m) in bgra_pixels.iter_mut().zip(mask_pixels.iter()) {
                    px[3] = if m[0] == 0 && m[1] == 0 && m[2] == 0 {
                        0xFF
                    } else {
                        0x00
                    };
                }
            } else {
                for px in bgra_pixels.iter_mut() {
                    px[3] = 0xFF;
                }
            }
        }

        // Convert BGRA -> RGBA in place.
        for px in bgra_pixels {
            px.swap(0, 2);
        }
        Some((width, height, bgra))
    }

    fn read_dib_bgra(hdc: HDC, hbm: HBITMAP, width: u32, height: u32) -> Option<Vec<u8>> {
        let byte_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let mut buf = vec![0u8; byte_len];
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // Top-down scanlines.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let lines = unsafe {
            GetDIBits(
                hdc,
                hbm,
                0,
                height,
                Some(buf.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            return None;
        }
        Some(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_catalog() -> AppCatalog {
        AppCatalog::new(vec![
            AppEntry {
                id: "app:vscode".to_string(),
                name: "Visual Studio Code".to_string(),
                launch_path: PathBuf::from(r"C:\ProgramData\...\Visual Studio Code.lnk"),
                subtitle: "Start Menu".to_string(),
                keywords: vec!["Editor".to_string()],
                icon_data_uri: Some("data:image/png;base64,AA==".to_string()),
                is_uwp: false,
            },
            AppEntry {
                id: "app:terminal".to_string(),
                name: "Windows Terminal".to_string(),
                launch_path: PathBuf::from(
                    r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                ),
                subtitle: "Windows App".to_string(),
                keywords: vec!["Terminal".to_string()],
                icon_data_uri: None,
                is_uwp: true,
            },
            AppEntry {
                id: "app:calc".to_string(),
                name: "Calculator".to_string(),
                launch_path: PathBuf::from(
                    r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
                ),
                subtitle: "Windows App".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: true,
            },
            AppEntry {
                id: "app:notepad".to_string(),
                name: "Notepad".to_string(),
                launch_path: PathBuf::from(r"C:\Windows\System32\notepad.exe"),
                subtitle: "Start Menu".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
            AppEntry {
                id: "app:taskmgr".to_string(),
                name: "Task Manager".to_string(),
                launch_path: PathBuf::from(r"C:\Windows\System32\Taskmgr.exe"),
                subtitle: "System".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
        ])
    }

    #[test]
    fn matches_prefix_substring_acronym_and_zh_aliases() {
        let catalog = sample_catalog();

        // Acronym & alias
        let vsc = catalog.search("vsc", 5);
        assert_eq!(vsc.first().map(|e| e.id.as_str()), Some("app:vscode"));
        assert_eq!(
            catalog.search("vscode", 5).first().map(|e| e.id.as_str()),
            Some("app:vscode")
        );

        // Bilingual ZH aliases
        assert_eq!(
            catalog.search("终端", 5).first().map(|e| e.id.as_str()),
            Some("app:terminal")
        );
        assert_eq!(
            catalog.search("计算器", 5).first().map(|e| e.id.as_str()),
            Some("app:calc")
        );
        assert_eq!(
            catalog.search("记事本", 5).first().map(|e| e.id.as_str()),
            Some("app:notepad")
        );
        assert_eq!(
            catalog
                .search("任务管理器", 5)
                .first()
                .map(|e| e.id.as_str()),
            Some("app:taskmgr")
        );

        // Initials & subsequence
        assert_eq!(
            catalog.search("tm", 5).first().map(|e| e.id.as_str()),
            Some("app:taskmgr")
        );

        // Reject path queries & empty query
        assert!(catalog.search("", 5).is_empty());
        assert!(catalog.search(r"C:\Windows\notepad", 5).is_empty());

        assert!(should_skip_app_name("Uninstall App"));
        assert!(should_skip_app_name("卸载应用"));
        assert!(!should_skip_app_name("Windows Terminal"));
    }

    #[test]
    fn png_encoder_and_icon_cache_produce_valid_png_chunks() {
        // 2x2 solid red/green/blue/white RGBA pixels
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let png = encode_rgba_png(2, 2, &rgba).expect("valid PNG bytes");
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");

        let encoded = base64_encode(&png);
        assert!(!encoded.is_empty());
        assert!(encoded.starts_with("iVBORw0KGgo"));

        let catalog = sample_catalog();
        assert_eq!(
            catalog.icon_for(&catalog.entries()[0]).as_deref(),
            Some("data:image/png;base64,AA==")
        );
        assert!(catalog.icon_for(&catalog.entries()[1]).is_none() || cfg!(windows));
    }

    #[test]
    fn strips_shell_apps_folder_prefix_for_aumid_lookup() {
        assert_eq!(
            strip_apps_folder_prefix(
                r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"
            ),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe!App")
        );
        assert_eq!(
            strip_apps_folder_prefix(r"SHELL:appsfolder\  App.Id!Main  "),
            Some("App.Id!Main")
        );
        assert_eq!(strip_apps_folder_prefix(r"shell:AppsFolder\"), None);
        assert_eq!(
            strip_apps_folder_prefix(r"C:\Windows\System32\notepad.exe"),
            None
        );
    }

    #[test]
    fn chinese_app_names_match_full_pinyin_and_initials() {
        let catalog = AppCatalog::new(vec![
            AppEntry {
                id: "app:wechat".to_string(),
                name: "微信".to_string(),
                launch_path: PathBuf::from(r"C:\Program Files\Tencent\WeChat\WeChat.exe"),
                subtitle: "Start Menu".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
            AppEntry {
                id: "app:dingtalk".to_string(),
                name: "钉钉".to_string(),
                launch_path: PathBuf::from(r"C:\Program Files\DingDing\DingtalkLauncher.exe"),
                subtitle: "Start Menu".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
            AppEntry {
                id: "app:wecom".to_string(),
                name: "企业微信".to_string(),
                launch_path: PathBuf::from(r"C:\Program Files\WXWork\WXWork.exe"),
                subtitle: "Start Menu".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
            AppEntry {
                id: "app:txhy".to_string(),
                name: "腾讯会议".to_string(),
                launch_path: PathBuf::from(r"C:\Program Files\Tencent\WeMeet\wemeetapp.exe"),
                subtitle: "Start Menu".to_string(),
                keywords: vec![],
                icon_data_uri: None,
                is_uwp: false,
            },
        ]);

        assert_eq!(
            catalog.search("wx", 5).first().map(|e| e.id.as_str()),
            Some("app:wechat")
        );
        assert_eq!(
            catalog.search("weixin", 5).first().map(|e| e.id.as_str()),
            Some("app:wechat")
        );
        assert_eq!(
            catalog.search("dd", 5).first().map(|e| e.id.as_str()),
            Some("app:dingtalk")
        );
        assert_eq!(
            catalog.search("dingding", 5).first().map(|e| e.id.as_str()),
            Some("app:dingtalk")
        );
        assert_eq!(
            catalog.search("qywx", 5).first().map(|e| e.id.as_str()),
            Some("app:wecom")
        );
        assert_eq!(
            catalog.search("txhy", 5).first().map(|e| e.id.as_str()),
            Some("app:txhy")
        );
        assert_eq!(
            catalog
                .search("tengxunhuiyi", 5)
                .first()
                .map(|e| e.id.as_str()),
            Some("app:txhy")
        );
    }

    #[cfg(windows)]
    #[test]
    fn discovers_live_windows_apps_with_start_menu_and_apps_folder() {
        let catalog = AppCatalog::discover();
        assert!(
            !catalog.entries().is_empty(),
            "expected at least one discovered Windows Start Menu or AppsFolder app"
        );
    }
}
