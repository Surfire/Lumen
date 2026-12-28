//! Windows File Explorer Find-As-You-Type (Listary-style) classifier, burst buffer,
//! bounded unindexed folder walker, and in-place Explorer tab resolver/locator (`#174`).

use crate::protocol::{ResultKind, ResultRow};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Low-level keyboard hook flags matching Win32 `LLKHF_INJECTED` and `LLKHF_LOWER_IL_INJECTED`.
pub const LLKHF_INJECTED_FLAG: u32 = 0x10;
pub const LLKHF_LOWER_IL_INJECTED_FLAG: u32 = 0x02;

/// Bounded unindexed folder walk safety limits.
pub const FAYT_WALK_MAX_DEPTH: usize = 4;
pub const FAYT_WALK_MAX_ENTRIES: usize = 5_000;
pub const FAYT_WALK_TIME_BUDGET_MS: u64 = 200;

/// Typeahead burst buffer window and cap so rapid typing while Lumen wakes (~20ms)
/// never drops characters 2..N.
pub const FAYT_BURST_WINDOW_MS: u64 = 250;
pub const FAYT_BURST_MAX_CHARS: usize = 16;

/// Win32 file attributes strictly skipped during unindexed FAYT walks (zero cloud hydration).
pub const WIN_ATTR_REPARSE_POINT: u32 = 0x0000_0400;
pub const WIN_ATTR_OFFLINE: u32 = 0x0000_1000;
pub const WIN_ATTR_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub const WIN_ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

const NOISE_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "__pycache__",
    ".hg",
    ".svn",
    ".venv",
];

/// Originating Windows File Explorer window/tab context captured when FAYT wakes Lumen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplorerFaytOrigin {
    pub hwnd: isize,
    pub tab_hwnd: isize,
    pub folder_path: PathBuf,
}

/// Returns `true` when `class` is a disallowed Explorer ancestor for FAYT, extending
/// `quicklook::is_disallowed_explorer_ancestor_class` with Win11 23H2/24H2 XAML hosts.
pub fn is_fayt_disallowed_ancestor_class(class: &str) -> bool {
    crate::quicklook::is_disallowed_explorer_ancestor_class(class)
        || matches!(
            class,
            "Microsoft.UI.Content.DesktopChildSiteBridge"
                | "Windows.UI.Input.InputSite.WindowClass"
                | "InputSiteWindowClass"
                | "DesktopWindowXamlSource"
                | "Xaml_WindowedPopupClass"
        )
}

/// Pure classifier deciding whether a `WH_KEYBOARD_LL` `WM_KEYDOWN` event should trigger
/// Explorer Find-As-You-Type.
///
/// - Rejects injected keys (`LLKHF_INJECTED` / `LLKHF_LOWER_IL_INJECTED`).
/// - Rejects any `Ctrl` / `Alt` / `Win` modifier.
/// - Allows ONLY printable ASCII `A-Z` (with optional `Shift` for uppercase) and `0-9`
///   (only without `Shift`, so punctuation symbols like `!@#` pass through cleanly).
/// - NEVER intercepts Space, Arrows, Enter, Esc, Tab, Backspace, Delete, or F1–F24.
pub fn classify_fayt_key(
    vk_code: u32,
    flags: u32,
    ctrl: bool,
    alt: bool,
    win: bool,
    shift: bool,
) -> Option<char> {
    if (flags & (LLKHF_INJECTED_FLAG | LLKHF_LOWER_IL_INJECTED_FLAG)) != 0 {
        return None;
    }
    if ctrl || alt || win {
        return None;
    }
    match vk_code {
        0x41..=0x5A => {
            let base = (vk_code as u8) as char;
            Some(if shift {
                base
            } else {
                base.to_ascii_lowercase()
            })
        }
        0x30..=0x39 if !shift => Some((vk_code as u8) as char),
        _ => None,
    }
}

/// Pure focus classifier determining whether the active foreground window and focused control
/// represent a Windows File Explorer file list eligible for Find-As-You-Type.
///
/// - Requires `CabinetWClass` or `ExploreWClass` (explicitly NOT Desktop `Progman` / `WorkerW`).
/// - Rejects menu mode, active text caret (`hwndCaret != 0`), and disallowed ancestors
///   (address bar, search box, nav tree, inline edit, Win11 XAML islands/popups).
/// - Requires focused control in the strict Explorer file-list allowlist.
pub fn is_fayt_focus_eligible(
    fg_class: &str,
    focus_class: &str,
    in_menu_mode: bool,
    has_caret: bool,
    has_disallowed_ancestor: bool,
) -> bool {
    if in_menu_mode || has_caret || has_disallowed_ancestor {
        return false;
    }
    if !crate::quicklook::is_explorer_window_class(fg_class) {
        return false;
    }
    matches!(
        focus_class,
        "DirectUIHWND"
            | "SysListView32"
            | "SHELLDLL_DefView"
            | "UIItemsView"
            | "DUIViewWndClassName"
            | "ShellTabWindowClass"
    )
}

/// Returns `true` when Win32 file attributes (with optional reparse tag) mark a cloud-only
/// placeholder or disallowed non-cloud reparse point (symlink/junction). Resident OneDrive /
/// Windows Cloud Filter directories and hydrated files carry `FILE_ATTRIBUTE_REPARSE_POINT`
/// with `IO_REPARSE_TAG_CLOUD*` and NO `RECALL_ON_*`/`OFFLINE` flags, so they are allowed
/// without triggering cloud hydration.
pub fn is_fayt_skipped_win_attrs_with_tag(attrs: u32, reparse_tag: Option<u32>) -> bool {
    if crate::preview::is_windows_placeholder_attrs(attrs) {
        return true;
    }
    if (attrs & WIN_ATTR_REPARSE_POINT) != 0 {
        return match reparse_tag {
            Some(tag) => crate::preview::is_disallowed_reparse(attrs, tag),
            None => true,
        };
    }
    false
}

/// Fast-path attribute check when no reparse tag is available: rejects cloud placeholders and
/// unverified reparse points.
pub fn is_fayt_skipped_win_attrs(attrs: u32) -> bool {
    is_fayt_skipped_win_attrs_with_tag(attrs, None)
}

/// Returns `true` when `dir_name` is a known build/VCS noise directory excluded from
/// bounded unindexed FAYT walks.
pub fn is_fayt_noise_dir_name(dir_name: &str) -> bool {
    NOISE_DIRS
        .iter()
        .any(|noise| dir_name.eq_ignore_ascii_case(noise))
}

/// Short-lived typeahead burst buffer (250ms window, max 16 chars) that captures rapid
/// follow-up keystrokes in Explorer while Lumen's launcher window wakes up (~20ms).
#[derive(Clone, Debug, Default)]
pub struct TypeaheadBuffer {
    owner: Option<(isize, isize)>,
    chars: String,
    last_push: Option<Instant>,
}

impl TypeaheadBuffer {
    pub const fn new() -> Self {
        Self {
            owner: None,
            chars: String::new(),
            last_push: None,
        }
    }

    /// Appends `ch` for `owner = (hwnd, tab_hwnd)` at `now`, resetting if the owner changed
    /// or the burst window (`250ms`) elapsed. Returns `false` if the 16-char cap is reached.
    pub fn push(&mut self, owner: (isize, isize), ch: char, now: Instant) -> bool {
        let expired = self.last_push.is_some_and(|prev| {
            now.saturating_duration_since(prev) > Duration::from_millis(FAYT_BURST_WINDOW_MS)
        });
        if self.owner != Some(owner) || expired {
            self.owner = Some(owner);
            self.chars.clear();
        }
        if self.chars.chars().count() >= FAYT_BURST_MAX_CHARS {
            self.last_push = Some(now);
            return false;
        }
        self.chars.push(ch);
        self.last_push = Some(now);
        true
    }

    /// Drains and returns the buffered burst string if it matches `owner` and is still fresh.
    pub fn take_for(&mut self, owner: (isize, isize), now: Instant) -> String {
        let expired = self.last_push.is_some_and(|prev| {
            now.saturating_duration_since(prev) > Duration::from_millis(FAYT_BURST_WINDOW_MS)
        });
        if self.owner != Some(owner) || expired {
            self.clear();
            return String::new();
        }
        let out = std::mem::take(&mut self.chars);
        self.last_push = None;
        self.owner = None;
        out
    }

    /// Returns the currently buffered text without clearing.
    pub fn peek(&self) -> &str {
        &self.chars
    }

    /// Clears all buffered typeahead state (called on dismiss or focus change).
    pub fn clear(&mut self) {
        self.owner = None;
        self.chars.clear();
        self.last_push = None;
    }
}

/// Single entry collected by a bounded unindexed local folder walk for FAYT.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaytLocalEntry {
    pub path: PathBuf,
    pub name: String,
    pub parent_display: String,
    pub is_dir: bool,
    pub depth: usize,
    pub mtime: Option<i64>,
    pub size_bytes: Option<u64>,
}

/// Output of a bounded unindexed local folder walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaytWalkResult {
    pub root: PathBuf,
    pub entries: Vec<FaytLocalEntry>,
    pub truncated: bool,
}

/// Performs a bounded, cancellable breadth-first walk of an unindexed local directory
/// (`max_depth`, `max_entries`, `time_budget`), strictly skipping cloud placeholders,
/// reparse points/symlinks, and noise directories.
pub fn walk_unindexed_folder(
    root: &Path,
    cancel: &AtomicBool,
    max_depth: usize,
    max_entries: usize,
    time_budget: Duration,
) -> FaytWalkResult {
    let start = Instant::now();
    let mut entries = Vec::new();
    let mut truncated = false;

    if max_depth == 0 || max_entries == 0 || cancel.load(Ordering::Relaxed) {
        return FaytWalkResult {
            root: root.to_path_buf(),
            entries,
            truncated: false,
        };
    }

    // Refuse to walk a symlink or cloud placeholder root.
    if should_skip_path_metadata(root) {
        return FaytWalkResult {
            root: root.to_path_buf(),
            entries,
            truncated: false,
        };
    }

    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0));

    while let Some((dir, depth)) = queue.pop_front() {
        if cancel.load(Ordering::Relaxed) {
            truncated = true;
            break;
        }
        if start.elapsed() >= time_budget {
            truncated = true;
            break;
        }
        if depth >= max_depth {
            continue;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for item in read_dir {
            if cancel.load(Ordering::Relaxed) || start.elapsed() >= time_budget {
                truncated = true;
                break;
            }
            let Ok(entry) = item else {
                continue;
            };
            let path = entry.path();
            let Some(name_str) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if name_str.is_empty() {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if crate::preview::metadata_is_cloud_placeholder_or_disallowed(&path, &meta) {
                continue;
            }
            let is_dir = meta.is_dir();
            if is_dir && is_fayt_noise_dir_name(&name_str) {
                continue;
            }
            let parent_display = path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_secs()).ok())
                .filter(|&secs| secs > 0);
            let size_bytes = (!is_dir).then_some(meta.len());
            entries.push(FaytLocalEntry {
                path: path.clone(),
                name: name_str,
                parent_display,
                is_dir,
                depth: depth + 1,
                mtime,
                size_bytes,
            });
            if entries.len() >= max_entries {
                truncated = true;
                break;
            }
            if is_dir && depth + 1 < max_depth {
                queue.push_back((path, depth + 1));
            }
        }
        if truncated {
            break;
        }
    }

    FaytWalkResult {
        root: root.to_path_buf(),
        entries,
        truncated,
    }
}

fn should_skip_path_metadata(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return true;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return true;
    }
    crate::preview::metadata_is_cloud_placeholder_or_disallowed(path, &meta)
}

/// Scores and filters unindexed FAYT entries using exact/prefix/substring, pinyin full/initials
/// (`lumen::pinyin_key_map`), and fuzzy subsequence matching.
#[cfg(test)]
pub fn score_fayt_entries(entries: &[FaytLocalEntry], query: &str, limit: usize) -> Vec<ResultRow> {
    score_fayt_entries_with_sort(entries, query, lumen_domain::SearchSort::Relevance, limit)
}

/// Scores, filters, and optionally sorts unindexed FAYT entries by time or size (`sort:*` / UI sort).
pub fn score_fayt_entries_with_sort(
    entries: &[FaytLocalEntry],
    query: &str,
    ui_sort: lumen_domain::SearchSort,
    limit: usize,
) -> Vec<ResultRow> {
    if limit == 0 || entries.is_empty() {
        return Vec::new();
    }
    let trimmed = query.trim();
    let mut inline_sort: Option<lumen_domain::SearchSort> = None;
    let mut tokens: Vec<String> = Vec::new();
    for raw_tok in trimmed.split_whitespace() {
        if let Some(parsed) = lumen_domain::SearchSort::parse_token(raw_tok) {
            inline_sort = Some(parsed);
            continue;
        }
        let lower = raw_tok.to_ascii_lowercase();
        if !lower.is_empty() {
            tokens.push(lower);
        }
    }
    let effective_sort = inline_sort.unwrap_or(ui_sort);
    let allow_fuzzy = !effective_sort.is_explicit();

    type ScoredFaytHit<'a> = (i32, &'a FaytLocalEntry, Vec<(usize, usize)>);
    let mut scored: Vec<ScoredFaytHit<'_>> = Vec::new();

    for entry in entries {
        if tokens.is_empty() {
            // Direct children first when query is empty.
            let base = if entry.depth == 1 { 200 } else { 100 } + if entry.is_dir { 10 } else { 0 }
                - (entry.depth as i32 * 5);
            scored.push((base, entry, Vec::new()));
            continue;
        }

        let name_lower = entry.name.to_lowercase();
        let mut total_score = 0i32;
        let mut all_matched = true;
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut pinyin_map_cache: Option<lumen::PinyinKeyMap> = None;

        for tok in &tokens {
            if name_lower == *tok {
                total_score += 1200;
                ranges.push((0, entry.name.chars().count()));
                continue;
            }
            if let Some(byte_idx) = name_lower.find(tok.as_str()) {
                let char_start = name_lower[..byte_idx].chars().count();
                let char_len = tok.chars().count();
                ranges.push((char_start, char_start + char_len));
                if byte_idx == 0 {
                    total_score += 900;
                } else {
                    total_score += 650 - (char_start as i32).min(150);
                }
                continue;
            }
            // Pinyin full & initials matching (ASCII query against CJK filename).
            if tok.is_ascii() {
                let map =
                    pinyin_map_cache.get_or_insert_with(|| lumen::pinyin_key_map(&entry.name));
                if let Some(pos) = map.initials.find(tok.as_str()) {
                    total_score += if pos == 0 { 820 } else { 580 };
                    if let Some(&(s, e)) = map.initial_char_spans.get(pos) {
                        let end = map
                            .initial_char_spans
                            .get(pos + tok.len().saturating_sub(1))
                            .map_or(e, |&(_, last_e)| last_e);
                        ranges.push((s, end));
                    }
                    continue;
                }
                if let Some(pos) = map.full.find(tok.as_str()) {
                    total_score += if pos == 0 { 780 } else { 520 };
                    continue;
                }
            }
            // Fuzzy ordered character subsequence match on filename (disabled under explicit sort).
            if allow_fuzzy
                && let Some((sub_score, sub_ranges)) = fuzzy_subsequence_match(&name_lower, tok)
            {
                total_score += sub_score;
                ranges.extend(sub_ranges);
                continue;
            }
            all_matched = false;
            break;
        }

        if !all_matched {
            continue;
        }

        // Shallow items (same folder = depth 1) get a clean boost over deeply nested items.
        total_score += if entry.depth == 1 {
            160
        } else {
            -(entry.depth as i32 * 25)
        };
        if entry.is_dir {
            total_score += 20;
        }
        scored.push((total_score, entry, merge_ranges(ranges)));
    }

    if effective_sort.is_explicit() {
        scored.sort_by(|a, b| {
            lumen_domain::search_fusion::compare_file_sort_meta(
                effective_sort,
                a.1.mtime,
                a.1.size_bytes,
                a.1.is_dir,
                b.1.mtime,
                b.1.size_bytes,
                b.1.is_dir,
            )
            .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
            .then_with(|| a.1.name.cmp(&b.1.name))
        });
    } else {
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.depth.cmp(&b.1.depth))
                .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
                .then_with(|| a.1.name.cmp(&b.1.name))
        });
    }
    scored.truncate(limit);

    scored
        .into_iter()
        .map(|(_, entry, highlight_ranges)| {
            let path_str = entry.path.to_string_lossy().into_owned();
            let category_badge = if entry.is_dir {
                Some("Folder".to_string())
            } else {
                entry
                    .path
                    .extension()
                    .and_then(|e| e.to_str())
                    .filter(|e| !e.is_empty())
                    .map(|e| e.to_ascii_uppercase())
            };
            ResultRow {
                id: format!("file:{path_str}"),
                title: entry.name.clone(),
                subtitle: entry.parent_display.clone(),
                path: Some(path_str),
                kind: ResultKind::File,
                availability: Some("local".to_string()),
                category_badge,
                icon_data_uri: None,
                symbol: Some(if entry.is_dir { "folder" } else { "file" }.to_string()),
                snippet: None,
                pdf_page: None,
                has_preview: false,
                highlight_ranges,
                mtime: entry.mtime,
                size_bytes: entry.size_bytes,
            }
        })
        .collect()
}

fn fuzzy_subsequence_match(haystack: &str, needle: &str) -> Option<(i32, Vec<(usize, usize)>)> {
    let n_chars: Vec<char> = needle.chars().collect();
    if n_chars.is_empty() {
        return None;
    }
    let mut ni = 0usize;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut prev_match: Option<usize> = None;
    let mut contiguous_bonus = 0i32;

    for (hi, ch) in haystack.chars().enumerate() {
        if ch == n_chars[ni] {
            if prev_match == Some(hi.saturating_sub(1)) {
                contiguous_bonus += 25;
            }
            ranges.push((hi, hi + 1));
            prev_match = Some(hi);
            ni += 1;
            if ni == n_chars.len() {
                break;
            }
        }
    }
    if ni != n_chars.len() {
        return None;
    }
    let score = 300 + contiguous_bonus - (haystack.chars().count() as i32).min(120);
    Some((score.max(50), ranges))
}

fn merge_ranges(mut ranges: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (s, e) in ranges {
        if s >= e {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
            continue;
        }
        merged.push((s, e));
    }
    merged
}

/// Strips the Win32 extended-length verbatim drive prefix (`\\?\C:\...` -> `C:\...`)
/// while preserving UNC paths (`\\server\share`, `\\?\UNC\...`) so they remain rejected.
pub fn strip_win_verbatim_prefix(raw: &str) -> &str {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return rest;
        }
    }
    raw
}

/// Validates that `path` is a verified local directory (rooted drive on Windows, existing dir,
/// non-symlink, non-placeholder; resident OneDrive `IO_REPARSE_TAG_CLOUD*` folders are allowed
/// via `crate::preview::metadata_is_cloud_placeholder_or_disallowed` with zero hydration).
/// Virtual shell paths (`This PC`, `Home`, `Recycle Bin`, `::{...}`) and UNC shares
/// fail cleanly and return `false`.
pub fn is_verified_local_directory(path: &Path) -> bool {
    let Some(s) = path.to_str() else {
        return false;
    };
    let trimmed = strip_win_verbatim_prefix(s.trim());
    if trimmed.is_empty() || trimmed.starts_with("::") || trimmed.starts_with(r"\\") {
        return false;
    }
    crate::preview::is_verified_local_directory(path)
}

/// Checks whether two filesystem paths represent the same directory (case-insensitive and
/// trailing-separator-insensitive on Windows).
pub fn paths_equal_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let raw = p.to_string_lossy();
        let stripped = strip_win_verbatim_prefix(raw.trim()).replace('/', "\\");
        let trimmed = stripped.trim_end_matches('\\');
        if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
            format!("{}\\", trimmed.to_ascii_lowercase())
        } else {
            trimmed.to_ascii_lowercase()
        }
    };
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && na == nb
}

/// Returns `true` when the foreground Explorer window belongs to a process accessible to Lumen
/// (not an elevated/higher-IL Explorer instance blocked by UIPI).
pub fn is_explorer_uipi_accessible(hwnd: isize) -> bool {
    #[cfg(windows)]
    {
        win32::is_explorer_uipi_accessible(hwnd)
    }
    #[cfg(not(windows))]
    {
        hwnd != 0
    }
}

/// Resolves the active local folder path of a Win11/Win10 File Explorer window/tab
/// (`CabinetWClass` / `ExploreWClass`). Returns `None` for virtual folders (`This PC`, `Home`,
/// `Recycle Bin`) or inaccessible tabs.
pub fn resolve_explorer_tab_folder(fg_hwnd: isize, active_tab_hwnd: isize) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win32::resolve_explorer_tab_folder(fg_hwnd, active_tab_hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = (fg_hwnd, active_tab_hwnd);
        None
    }
}

/// Attempts in-place Explorer locate (`SelectItem` for same-folder files, `BrowseObject` for
/// subfolders) in `origin`. Returns `Ok(true)` when handled in-place, or `Ok(false)` when the
/// caller should fall back to `reveal` / `open`.
pub fn locate_in_explorer_origin(
    origin: &ExplorerFaytOrigin,
    target: &Path,
) -> anyhow::Result<bool> {
    #[cfg(windows)]
    {
        win32::locate_in_explorer_origin(origin, target)
    }
    #[cfg(not(windows))]
    {
        let _ = (origin, target);
        Ok(false)
    }
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::ffi::OsStr;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize, IBindCtx, IServiceProvider,
    };
    use windows::Win32::System::Ole::IOleWindow;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4};
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        IFolderView, ILFindLastID, IPersistFolder2, IShellBrowser, IShellView, IShellWindows,
        IWebBrowserApp, SBSP_ABSOLUTE, SBSP_SAMEBROWSER, SHGetPathFromIDListW, SHParseDisplayName,
        SID_STopLevelBrowser, SVSI_DESELECTOTHERS, SVSI_ENSUREVISIBLE, SVSI_FOCUSED, SVSI_SELECT,
        ShellWindows,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowThreadProcessId, IsChild, IsWindow, IsWindowVisible,
        SetForegroundWindow,
    };
    use windows_core::{Interface, PCWSTR, w};

    struct ComInitGuard {
        should_uninit: bool,
    }

    impl ComInitGuard {
        fn enter() -> Option<Self> {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Some(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self {
                    should_uninit: false,
                })
            } else {
                None
            }
        }
    }

    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct HandleGuard(HANDLE);

    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct PidlGuard(*mut ITEMIDLIST);

    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.cast())) };
            }
        }
    }

    fn variant_i4(value: i32) -> VARIANT {
        VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_I4,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 { lVal: value },
                }),
            },
        }
    }

    fn is_process_elevated(proc_handle: HANDLE) -> Option<bool> {
        let mut token = HANDLE::default();
        unsafe { OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token) }.ok()?;
        let _token_guard = HandleGuard(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut ret_len,
            )
        }
        .ok()?;
        Some(elevation.TokenIsElevated != 0)
    }

    pub(super) fn is_explorer_uipi_accessible(hwnd_raw: isize) -> bool {
        if hwnd_raw == 0 {
            return false;
        }
        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return false;
        }
        let Ok(target_proc) =
            (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            // Access denied or higher integrity level: fail-safe pass-through.
            return false;
        };
        let _proc_guard = HandleGuard(target_proc);
        let target_elevated = is_process_elevated(target_proc).unwrap_or(false);
        if !target_elevated {
            return true;
        }
        is_process_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)
    }

    fn find_matching_shell_browser(
        target_hwnd: isize,
        active_tab_hwnd: isize,
    ) -> Option<(IShellBrowser, IShellView)> {
        if target_hwnd == 0 {
            return None;
        }
        let shell_windows: IShellWindows =
            unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }.ok()?;
        let count = unsafe { shell_windows.Count() }.ok()?;

        let target_window = HWND(target_hwnd as *mut core::ffi::c_void);
        let explicit_tab = (active_tab_hwnd != 0)
            .then_some(HWND(active_tab_hwnd as *mut core::ffi::c_void))
            .filter(|h| unsafe { IsWindow(Some(*h)).as_bool() });
        if active_tab_hwnd != 0 && explicit_tab.is_none() {
            return None;
        }
        let mut active_tab = explicit_tab;
        if active_tab.is_none() {
            let mut prev_tab: Option<HWND> = None;
            while let Ok(tab) = unsafe {
                FindWindowExW(
                    Some(target_window),
                    prev_tab,
                    w!("ShellTabWindowClass"),
                    PCWSTR::null(),
                )
            } {
                if tab.0.is_null() {
                    break;
                }
                if unsafe { IsWindowVisible(tab).as_bool() } {
                    active_tab = Some(tab);
                    break;
                }
                if active_tab.is_none() {
                    active_tab = Some(tab);
                }
                prev_tab = Some(tab);
            }
        }
        let active_defview = active_tab.and_then(|tab| {
            unsafe { FindWindowExW(Some(tab), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }.ok()
        });
        let mut fallback: Option<(IShellBrowser, IShellView)> = None;

        for idx in 0..count {
            let var = variant_i4(idx);
            let Ok(disp) = (unsafe { shell_windows.Item(&var) }) else {
                continue;
            };
            let Ok(browser) = disp.cast::<IWebBrowserApp>() else {
                continue;
            };
            let Ok(bw_hwnd) = (unsafe { browser.HWND() }) else {
                continue;
            };
            if bw_hwnd.0 != target_hwnd {
                continue;
            }
            let Ok(sp) = browser.cast::<IServiceProvider>() else {
                continue;
            };
            let Ok(shell_browser) =
                (unsafe { sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) })
            else {
                continue;
            };
            let browser_tab_hwnd = shell_browser
                .cast::<IOleWindow>()
                .ok()
                .and_then(|w| unsafe { w.GetWindow().ok() });
            let Ok(shell_view) = (unsafe { shell_browser.QueryActiveShellView() }) else {
                continue;
            };
            let view_hwnd = shell_view
                .cast::<IOleWindow>()
                .ok()
                .and_then(|w| unsafe { w.GetWindow().ok() });
            let is_active_tab = active_tab.is_some_and(|tab| {
                browser_tab_hwnd == Some(tab)
                    || view_hwnd.is_some_and(|vh| unsafe { IsChild(tab, vh).as_bool() })
            }) || active_defview.is_some_and(|dv| view_hwnd == Some(dv));
            if is_active_tab {
                return Some((shell_browser, shell_view));
            }
            if active_tab_hwnd != 0 {
                continue;
            }
            if fallback.is_none() {
                fallback = Some((shell_browser, shell_view));
            }
        }
        fallback
    }

    fn folder_path_from_shell_view(shell_view: &IShellView) -> Option<PathBuf> {
        let folder_view: IFolderView = shell_view.cast().ok()?;
        let persist: IPersistFolder2 = unsafe { folder_view.GetFolder().ok()? };
        let pidl_raw = unsafe { persist.GetCurFolder().ok()? };
        let _pidl_guard = PidlGuard(pidl_raw);
        if pidl_raw.is_null() {
            return None;
        }
        let mut buf = [0u16; 260];
        let ok = unsafe { SHGetPathFromIDListW(pidl_raw, &mut buf) }.as_bool();
        if !ok {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len == 0 {
            return None;
        }
        let path = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
        is_verified_local_directory(&path).then_some(path)
    }

    pub(super) fn resolve_explorer_tab_folder(
        fg_hwnd: isize,
        active_tab_hwnd: isize,
    ) -> Option<PathBuf> {
        let _com = ComInitGuard::enter()?;
        let (_, shell_view) = find_matching_shell_browser(fg_hwnd, active_tab_hwnd)?;
        folder_path_from_shell_view(&shell_view)
    }

    pub(super) fn locate_in_explorer_origin(
        origin: &ExplorerFaytOrigin,
        target: &Path,
    ) -> anyhow::Result<bool> {
        let hwnd = HWND(origin.hwnd as *mut core::ffi::c_void);
        if origin.hwnd == 0 || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Ok(false);
        }
        let Some(_com) = ComInitGuard::enter() else {
            return Ok(false);
        };
        let Some((shell_browser, shell_view)) =
            find_matching_shell_browser(origin.hwnd, origin.tab_hwnd)
        else {
            return Ok(false);
        };
        let Some(live_folder) = folder_path_from_shell_view(&shell_view) else {
            return Ok(false);
        };
        if !paths_equal_dir(&live_folder, &origin.folder_path) {
            return Ok(false);
        }

        let target_wide: Vec<u16> = OsStr::new(target)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        // Case 1: Target is a direct child of the originating folder -> select it in place.
        if target
            .parent()
            .is_some_and(|parent| paths_equal_dir(parent, &origin.folder_path))
        {
            let mut full_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if unsafe {
                SHParseDisplayName(
                    PCWSTR(target_wide.as_ptr()),
                    None::<&IBindCtx>,
                    &mut full_pidl,
                    0,
                    None,
                )
            }
            .is_err()
                || full_pidl.is_null()
            {
                return Ok(false);
            }
            let _guard = PidlGuard(full_pidl);
            let child_pidl = unsafe { ILFindLastID(full_pidl) };
            if child_pidl.is_null() {
                return Ok(false);
            }
            let flags =
                (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_ENSUREVISIBLE.0 | SVSI_FOCUSED.0)
                    as u32;
            if unsafe { shell_view.SelectItem(child_pidl, flags) }.is_ok() {
                unsafe {
                    let _ = SetForegroundWindow(hwnd);
                }
                return Ok(true);
            }
            return Ok(false);
        }

        // Case 2: Target is a subfolder -> navigate originating tab in-place via BrowseObject.
        if is_verified_local_directory(target) {
            let mut folder_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if unsafe {
                SHParseDisplayName(
                    PCWSTR(target_wide.as_ptr()),
                    None::<&IBindCtx>,
                    &mut folder_pidl,
                    0,
                    None,
                )
            }
            .is_err()
                || folder_pidl.is_null()
            {
                return Ok(false);
            }
            let _guard = PidlGuard(folder_pidl);
            if unsafe { shell_browser.BrowseObject(folder_pidl, SBSP_SAMEBROWSER | SBSP_ABSOLUTE) }
                .is_ok()
            {
                unsafe {
                    let _ = SetForegroundWindow(hwnd);
                }
                return Ok(true);
            }
        }

        // Case 3: Nested file in subfolder or failed COM -> fall back to reveal/open.
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("lumen-fayt-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn key_classifier_accepts_alphanumeric_and_rejects_injected_modifiers_and_nav_keys() {
        assert_eq!(
            classify_fayt_key(0x41, 0, false, false, false, false),
            Some('a')
        );
        assert_eq!(
            classify_fayt_key(0x5A, 0, false, false, false, true),
            Some('Z')
        );
        assert_eq!(
            classify_fayt_key(0x35, 0, false, false, false, false),
            Some('5')
        );
        // Shift+digit produces symbol (!@#), must NOT be hijacked as digit.
        assert_eq!(classify_fayt_key(0x31, 0, false, false, false, true), None);

        // Injected keys MUST be rejected.
        assert_eq!(
            classify_fayt_key(0x41, LLKHF_INJECTED_FLAG, false, false, false, false),
            None
        );
        assert_eq!(
            classify_fayt_key(
                0x41,
                LLKHF_LOWER_IL_INJECTED_FLAG,
                false,
                false,
                false,
                false
            ),
            None
        );

        // Any Ctrl / Alt / Win modifier MUST be rejected.
        assert_eq!(classify_fayt_key(0x43, 0, true, false, false, false), None);
        assert_eq!(classify_fayt_key(0x43, 0, false, true, false, false), None);
        assert_eq!(classify_fayt_key(0x45, 0, false, false, true, false), None);

        // Navigation, Space, Enter, Esc, Tab, Backspace, Delete, F1-F24 MUST NEVER be intercepted.
        for vk in [
            0x20, 0x25, 0x26, 0x27, 0x28, 0x0D, 0x1B, 0x09, 0x08, 0x2E, 0x70, 0x71, 0x7B, 0x87,
        ] {
            assert_eq!(
                classify_fayt_key(vk, 0, false, false, false, false),
                None,
                "vk 0x{vk:X} must never be intercepted by FAYT"
            );
        }
    }

    #[test]
    fn focus_classifier_enforces_explorer_only_caret_menu_and_win11_xaml_guards() {
        for fg in ["CabinetWClass", "ExploreWClass"] {
            for focus in [
                "DirectUIHWND",
                "SysListView32",
                "SHELLDLL_DefView",
                "UIItemsView",
                "DUIViewWndClassName",
                "ShellTabWindowClass",
            ] {
                assert!(is_fayt_focus_eligible(fg, focus, false, false, false));
                assert!(!is_fayt_focus_eligible(fg, focus, true, false, false));
                assert!(!is_fayt_focus_eligible(fg, focus, false, true, false));
                assert!(!is_fayt_focus_eligible(fg, focus, false, false, true));
            }
            // Reject inline rename Edit / SearchBox / TreeView / Win11 XAML hosts as focus class.
            for bad_focus in [
                "Edit",
                "SearchEditBoxWrapperClass",
                "SysTreeView32",
                "Microsoft.UI.Content.DesktopChildSiteBridge",
                "Windows.UI.Input.InputSite.WindowClass",
                "Xaml_WindowedPopupClass",
            ] {
                assert!(!is_fayt_focus_eligible(fg, bad_focus, false, false, false));
            }
        }

        // Desktop shell classes (Progman / WorkerW) are NEVER eligible for FAYT.
        assert!(!is_fayt_focus_eligible(
            "Progman",
            "SysListView32",
            false,
            false,
            false
        ));
        assert!(!is_fayt_focus_eligible(
            "WorkerW",
            "SysListView32",
            false,
            false,
            false
        ));

        // Extended ancestor denylist catches Win11 23H2/24H2 XAML bridges and popups.
        for xaml in [
            "Microsoft.UI.Content.DesktopChildSiteBridge",
            "Windows.UI.Input.InputSite.WindowClass",
            "InputSiteWindowClass",
            "DesktopWindowXamlSource",
            "Xaml_WindowedPopupClass",
            "SearchEditBoxWrapperClass",
            "Address Band Root",
            "Edit",
        ] {
            assert!(is_fayt_disallowed_ancestor_class(xaml));
        }
        assert!(!is_fayt_disallowed_ancestor_class("ShellTabWindowClass"));
    }

    #[test]
    fn typeahead_burst_buffer_preserves_rapid_chars_caps_at_16_and_resets_on_expiry_or_owner_change()
     {
        let mut buf = TypeaheadBuffer::new();
        let t0 = Instant::now();
        assert!(buf.push((100, 200), 'r', t0));
        assert!(buf.push((100, 200), 'e', t0 + Duration::from_millis(15)));
        assert!(buf.push((100, 200), 'p', t0 + Duration::from_millis(30)));
        assert_eq!(buf.peek(), "rep");
        assert_eq!(
            buf.take_for((100, 200), t0 + Duration::from_millis(40)),
            "rep"
        );
        assert_eq!(buf.peek(), "");

        // Enforce 16-char cap.
        for i in 0..20 {
            let accepted = buf.push((100, 200), 'a', t0 + Duration::from_millis(i * 5));
            assert_eq!(accepted, i < FAYT_BURST_MAX_CHARS as u64);
        }
        assert_eq!(buf.peek().len(), FAYT_BURST_MAX_CHARS);

        // Expiry past 250ms clears previous burst.
        assert!(buf.push((100, 200), 'x', t0 + Duration::from_millis(500)));
        assert_eq!(buf.peek(), "x");

        // Owner change clears previous burst.
        assert!(buf.push((100, 201), 'y', t0 + Duration::from_millis(510)));
        assert_eq!(buf.peek(), "y");

        // Taking for wrong owner clears safely.
        assert_eq!(
            buf.take_for((999, 201), t0 + Duration::from_millis(520)),
            ""
        );
    }

    #[test]
    fn win_cloud_placeholder_and_reparse_attributes_are_strictly_skipped() {
        assert!(is_fayt_skipped_win_attrs(WIN_ATTR_RECALL_ON_DATA_ACCESS));
        assert!(is_fayt_skipped_win_attrs(WIN_ATTR_RECALL_ON_OPEN));
        assert!(is_fayt_skipped_win_attrs(WIN_ATTR_OFFLINE));
        assert!(is_fayt_skipped_win_attrs(WIN_ATTR_REPARSE_POINT));
        assert!(!is_fayt_skipped_win_attrs(0x20)); // FILE_ATTRIBUTE_ARCHIVE
        assert!(!is_fayt_skipped_win_attrs(0x10)); // FILE_ATTRIBUTE_DIRECTORY

        // Resident OneDrive/Cloud-Filter folder or downloaded file (REPARSE_POINT + IO_REPARSE_TAG_CLOUD,
        // without RECALL_ON_*/OFFLINE) MUST be allowed so Win11 Desktop/Documents work in FAYT.
        assert!(!is_fayt_skipped_win_attrs_with_tag(
            0x10 | WIN_ATTR_REPARSE_POINT,
            Some(0x9000_101A), // IO_REPARSE_TAG_CLOUD
        ));
        // Online-only OneDrive placeholder MUST still be skipped even with cloud tag.
        assert!(is_fayt_skipped_win_attrs_with_tag(
            WIN_ATTR_REPARSE_POINT | WIN_ATTR_RECALL_ON_DATA_ACCESS,
            Some(0x9000_101A),
        ));
        // Non-cloud symlink/junction reparse tag MUST be skipped.
        assert!(is_fayt_skipped_win_attrs_with_tag(
            0x10 | WIN_ATTR_REPARSE_POINT,
            Some(0xA000_0003), // IO_REPARSE_TAG_MOUNT_POINT
        ));

        // Verbatim local drive prefix (`\\?\C:\...`) normalizes cleanly while UNC stays rejected.
        assert_eq!(
            strip_win_verbatim_prefix(r"\\?\C:\Projects\Lumen"),
            r"C:\Projects\Lumen"
        );
        assert_eq!(
            strip_win_verbatim_prefix(r"\\?\UNC\server\share"),
            r"\\?\UNC\server\share"
        );
        assert!(paths_equal_dir(
            Path::new(r"\\?\C:\Projects\Lumen\"),
            Path::new(r"c:/projects/lumen")
        ));
    }

    #[test]
    fn unindexed_walk_respects_bounds_skips_noise_and_symlinks_and_matches_pinyin() {
        let root = unique_temp_dir("walk");
        fs::write(root.join("财务报表2026.xlsx"), b"ok").unwrap();
        fs::write(root.join("Budget_Q4.pdf"), b"ok").unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::write(root.join("node_modules/pkg/ignored.js"), b"x").unwrap();
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::write(root.join(".git/objects/ignored"), b"x").unwrap();
        fs::create_dir_all(root.join("Reports/2026")).unwrap();
        fs::write(root.join("Reports/2026/summary.docx"), b"ok").unwrap();

        #[cfg(unix)]
        {
            let _ = std::os::unix::fs::symlink(root.join("Budget_Q4.pdf"), root.join("link.pdf"));
        }

        let cancel = AtomicBool::new(false);
        let walked = walk_unindexed_folder(
            &root,
            &cancel,
            FAYT_WALK_MAX_DEPTH,
            FAYT_WALK_MAX_ENTRIES,
            Duration::from_secs(2),
        );
        assert!(!walked.truncated);
        assert!(
            walked
                .entries
                .iter()
                .all(|e| !e.path.to_string_lossy().contains("node_modules"))
        );
        assert!(
            walked
                .entries
                .iter()
                .all(|e| !e.path.to_string_lossy().contains(".git"))
        );
        assert!(walked.entries.iter().all(|e| e.name != "link.pdf"));

        // Pinyin initials match "cwbb" -> "财务报表2026.xlsx"
        let pinyin_hits = score_fayt_entries(&walked.entries, "cwbb", 10);
        assert_eq!(pinyin_hits.len(), 1);
        assert_eq!(pinyin_hits[0].title, "财务报表2026.xlsx");

        // Substring match for nested file
        let nested_hits = score_fayt_entries(&walked.entries, "summary", 10);
        assert_eq!(nested_hits.len(), 1);
        assert_eq!(nested_hits[0].title, "summary.docx");
        assert!(nested_hits[0].mtime.is_some());
        assert!(nested_hits[0].size_bytes.is_some());

        // Explicit sort (inline `sort:size` & UI `TimeDesc` / `SizeDesc`) orders files with
        // directories last (`NULLS LAST`) and strips `sort:` from literal matching.
        let synthetic = vec![
            FaytLocalEntry {
                path: root.join("sub"),
                name: "sub".to_string(),
                parent_display: root.to_string_lossy().into_owned(),
                is_dir: true,
                depth: 1,
                mtime: Some(5_000),
                size_bytes: None,
            },
            FaytLocalEntry {
                path: root.join("report_small.txt"),
                name: "report_small.txt".to_string(),
                parent_display: root.to_string_lossy().into_owned(),
                is_dir: false,
                depth: 1,
                mtime: Some(3_000),
                size_bytes: Some(128),
            },
            FaytLocalEntry {
                path: root.join("report_big.txt"),
                name: "report_big.txt".to_string(),
                parent_display: root.to_string_lossy().into_owned(),
                is_dir: false,
                depth: 1,
                mtime: Some(1_000),
                size_bytes: Some(9_999_999),
            },
            FaytLocalEntry {
                path: root.join("report_mid.txt"),
                name: "report_mid.txt".to_string(),
                parent_display: root.to_string_lossy().into_owned(),
                is_dir: false,
                depth: 1,
                mtime: Some(4_000),
                size_bytes: Some(4_096),
            },
        ];
        let by_size = score_fayt_entries_with_sort(
            &synthetic,
            "sort:size",
            lumen_domain::SearchSort::Relevance,
            10,
        );
        let size_names: Vec<&str> = by_size.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            size_names,
            vec![
                "report_big.txt",
                "report_mid.txt",
                "report_small.txt",
                "sub"
            ]
        );
        assert_eq!(by_size[0].size_bytes, Some(9_999_999));
        assert_eq!(by_size[3].size_bytes, None);

        let by_time = score_fayt_entries_with_sort(
            &synthetic,
            "report",
            lumen_domain::SearchSort::TimeDesc,
            10,
        );
        let time_names: Vec<&str> = by_time.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(
            time_names,
            vec!["report_mid.txt", "report_small.txt", "report_big.txt"]
        );
        assert_eq!(by_time[0].mtime, Some(4_000));

        // Cancellation stops walk cleanly
        let cancelled = AtomicBool::new(true);
        let empty = walk_unindexed_folder(
            &root,
            &cancelled,
            FAYT_WALK_MAX_DEPTH,
            FAYT_WALK_MAX_ENTRIES,
            Duration::from_secs(2),
        );
        assert!(empty.entries.is_empty());

        let _ = fs::remove_dir_all(&root);
    }
}
