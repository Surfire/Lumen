//! Zero-extension cross-platform browser tab enumeration, 5-second TTL cache,
//! private/incognito window exclusion, and Win32 UI Automation actions (`#167`).
//!
//! - Uses native Win32 UI Automation (`IUIAutomation`) on background worker threads
//!   initialized with MTA COM (`COINIT_MULTITHREADED`) — zero browser extensions,
//!   zero `--remote-debugging-port`, and zero disk persistence.
//! - Strictly skips Incognito / InPrivate / Private Browsing windows via
//!   [`lumen_domain::browser_tabs::is_private_window_title`] before walking UIA trees.

use anyhow::{Result, bail};
use lumen_domain::browser_tabs::{
    BrowserTab, MAIN_SEARCH_MAX_TAB_HITS, ScoredBrowserTab, format_markdown_link,
    is_private_window_title, rank_browser_tabs,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// In-memory cache TTL (5 seconds) for enumerated open browser tabs.
pub const BROWSER_TAB_CACHE_TTL_MS: u64 = 5_000;

/// Platform-enriched browser tab snapshot (kept strictly in memory, never persisted to disk).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformBrowserTab {
    pub tab: BrowserTab,
    /// Native top-level browser window handle (`0` in synthetic cross-platform unit tests).
    pub hwnd: isize,
}

impl PlatformBrowserTab {
    /// Stable launcher `ResultRow.id` encoding `(hwnd, window_index, tab_index)`.
    pub fn row_id(&self) -> String {
        format!(
            "tab:{}:{}:{}",
            self.hwnd, self.tab.window_index, self.tab.tab_index
        )
    }
}

/// Ranked platform browser tab paired with its domain relevance score.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedPlatformTab {
    pub entry: PlatformBrowserTab,
    pub score: i32,
}

/// Addressing descriptor used when activating, closing, or resolving a browser tab's URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BrowserTabTarget {
    pub row_id: String,
    pub browser: String,
    pub hwnd: isize,
    pub window_index: u32,
    pub tab_index: u32,
    pub title: String,
    pub url: String,
}

impl BrowserTabTarget {
    pub fn from_platform_tab(pt: &PlatformBrowserTab) -> Self {
        Self {
            row_id: pt.row_id(),
            browser: pt.tab.browser.clone(),
            hwnd: pt.hwnd,
            window_index: pt.tab.window_index,
            tab_index: pt.tab.tab_index,
            title: pt.tab.title.clone(),
            url: pt.tab.url.clone(),
        }
    }

    /// Parses fallback coordinates from `tab:<hwnd>:<window_index>:<tab_index>`.
    pub fn from_row_fields(row_id: &str, title: &str, url: Option<&str>) -> Option<Self> {
        let rest = row_id.trim().strip_prefix("tab:")?;
        let mut parts = rest.split(':');
        let hwnd: isize = parts.next()?.parse().ok()?;
        let window_index: u32 = parts.next()?.parse().ok()?;
        let tab_index: u32 = parts.next()?.parse().ok()?;
        Some(Self {
            row_id: row_id.trim().to_string(),
            browser: String::new(),
            hwnd,
            window_index,
            tab_index,
            title: title.to_string(),
            url: url.unwrap_or("").trim().to_string(),
        })
    }
}

/// Pluggable browser-tab enumeration and UIA action backend (Win32 UIA in production,
/// deterministic mock provider in unit/integration tests across macOS, Linux, and Windows).
pub trait BrowserTabProvider: Send + Sync {
    fn list_open_tabs(&self) -> Vec<PlatformBrowserTab>;
    fn activate_tab(&self, target: &BrowserTabTarget) -> Result<()>;
    fn close_tab(&self, target: &BrowserTabTarget) -> Result<()>;
    fn resolve_tab_url(&self, target: &BrowserTabTarget) -> Option<String>;
}

/// Returns the default platform browser tab provider (`Win32UiaBrowserTabProvider` on Windows,
/// no-op stub on non-Windows hosts).
pub fn default_browser_tab_provider() -> Arc<dyn BrowserTabProvider> {
    #[cfg(windows)]
    {
        Arc::new(win32_uia::Win32UiaBrowserTabProvider)
    }
    #[cfg(not(windows))]
    {
        Arc::new(NoopBrowserTabProvider)
    }
}

/// Non-Windows stub provider used when running cross-platform `lumen-win` tests on macOS/Linux.
#[derive(Debug, Default)]
pub struct NoopBrowserTabProvider;

impl BrowserTabProvider for NoopBrowserTabProvider {
    fn list_open_tabs(&self) -> Vec<PlatformBrowserTab> {
        Vec::new()
    }

    fn activate_tab(&self, _target: &BrowserTabTarget) -> Result<()> {
        bail!("browser tab activation is only supported on Windows")
    }

    fn close_tab(&self, _target: &BrowserTabTarget) -> Result<()> {
        bail!("browser tab close is only supported on Windows")
    }

    fn resolve_tab_url(&self, target: &BrowserTabTarget) -> Option<String> {
        let trimmed = target.url.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }
}

#[derive(Clone, Debug, Default)]
struct CachedTabSnapshot {
    tabs: Vec<PlatformBrowserTab>,
    captured_at_ms: Option<u64>,
}

/// Thread-safe, strictly in-memory `5s` TTL browser tab cache.
#[derive(Debug, Default)]
pub struct BrowserTabCache {
    inner: Mutex<CachedTabSnapshot>,
    refreshing: AtomicBool,
}

impl BrowserTabCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when an in-memory snapshot was captured within [`BROWSER_TAB_CACHE_TTL_MS`].
    pub fn is_fresh(&self, now_ms: u64) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .captured_at_ms
            .is_some_and(|ts| now_ms.saturating_sub(ts) <= BROWSER_TAB_CACHE_TTL_MS)
    }

    /// Returns `true` when at least one snapshot has been captured (even if older than 5s).
    pub fn has_snapshot(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.captured_at_ms.is_some()
    }

    /// Invalidates the cached tab snapshot (e.g., immediately after closing a tab).
    pub fn invalidate(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.tabs.clear();
        guard.captured_at_ms = None;
    }

    /// Replaces the in-memory snapshot after stripping any private/incognito entries.
    pub fn store_snapshot(&self, tabs: Vec<PlatformBrowserTab>, now_ms: u64) {
        let sanitized: Vec<PlatformBrowserTab> = tabs
            .into_iter()
            .filter(|pt| {
                !pt.tab.title.trim().is_empty()
                    && !is_private_window_title(&pt.tab.title)
                    && !is_private_window_title(&pt.tab.browser)
            })
            .collect();
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.tabs = sanitized;
        guard.captured_at_ms = Some(now_ms);
    }

    /// Looks up a cached tab by `ResultRow.id` (`tab:<hwnd>:<win>:<idx>`).
    pub fn find_by_row_id(&self, row_id: &str) -> Option<PlatformBrowserTab> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.tabs.iter().find(|pt| pt.row_id() == row_id).cloned()
    }

    /// Non-blocking hot-path lookup: ranks cached tabs ONLY when the snapshot is within the
    /// `5s` TTL (`now_ms - captured_at_ms <= 5_000`), returning `None` when cold or stale so the
    /// caller never blocks keystroke search on UI Automation IPC.
    pub fn try_search_cached(
        &self,
        query: &str,
        max_results: usize,
        main_search_blend: bool,
        now_ms: u64,
    ) -> Option<Vec<RankedPlatformTab>> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let captured_at = guard.captured_at_ms?;
        if now_ms.saturating_sub(captured_at) > BROWSER_TAB_CACHE_TTL_MS {
            return None;
        }
        Some(rank_platform_tabs(
            &guard.tabs,
            query,
            max_results,
            main_search_blend,
        ))
    }

    /// Background-worker entry point: returns cached results if fresh (`<= 5s`), otherwise
    /// enumerates open tabs via `provider` (coalescing concurrent refreshes), updates the
    /// in-memory cache, and ranks against `query`.
    pub fn search_or_refresh(
        &self,
        provider: &dyn BrowserTabProvider,
        query: &str,
        max_results: usize,
        main_search_blend: bool,
        now_ms: u64,
    ) -> Vec<RankedPlatformTab> {
        if let Some(cached) = self.try_search_cached(query, max_results, main_search_blend, now_ms)
        {
            return cached;
        }

        if !self.refreshing.swap(true, Ordering::AcqRel) {
            struct ResetFlag<'a>(&'a AtomicBool);
            impl Drop for ResetFlag<'_> {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _guard = ResetFlag(&self.refreshing);
            let fresh_tabs = provider.list_open_tabs();
            self.store_snapshot(fresh_tabs, now_ms);
        }

        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        rank_platform_tabs(&guard.tabs, query, max_results, main_search_blend)
    }
}

/// Ranks a slice of [`PlatformBrowserTab`] items via [`lumen_domain::browser_tabs::rank_browser_tabs`]
/// while preserving each item's `hwnd` association even when two windows have identical tab titles.
pub fn rank_platform_tabs(
    tabs: &[PlatformBrowserTab],
    query: &str,
    max_results: usize,
    main_search_blend: bool,
) -> Vec<RankedPlatformTab> {
    if tabs.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let cap = if main_search_blend {
        max_results.min(MAIN_SEARCH_MAX_TAB_HITS)
    } else {
        max_results
    };
    let domain_tabs: Vec<BrowserTab> = tabs.iter().map(|pt| pt.tab.clone()).collect();
    let scored: Vec<ScoredBrowserTab> =
        rank_browser_tabs(&domain_tabs, query, cap, main_search_blend);
    if scored.is_empty() {
        return Vec::new();
    }

    let mut used = vec![false; tabs.len()];
    let mut out = Vec::with_capacity(scored.len());
    for item in scored {
        if let Some((idx, pt)) = tabs
            .iter()
            .enumerate()
            .find(|(idx, cand)| !used[*idx] && cand.tab == item.tab)
        {
            used[idx] = true;
            out.push(RankedPlatformTab {
                entry: pt.clone(),
                score: item.score,
            });
        }
    }
    out
}

/// Maps a Windows browser executable filename (case-insensitive) to its canonical display name.
pub fn canonical_browser_display_name(exe_name: &str) -> Option<&'static str> {
    let base = exe_name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe_name)
        .trim();
    if base.eq_ignore_ascii_case("chrome.exe") {
        Some("Google Chrome")
    } else if base.eq_ignore_ascii_case("msedge.exe") {
        Some("Microsoft Edge")
    } else if base.eq_ignore_ascii_case("brave.exe") {
        Some("Brave")
    } else if base.eq_ignore_ascii_case("vivaldi.exe") {
        Some("Vivaldi")
    } else if base.eq_ignore_ascii_case("arc.exe") {
        Some("Arc")
    } else if base.eq_ignore_ascii_case("firefox.exe") {
        Some("Firefox")
    } else {
        None
    }
}

/// Normalizes a browser address-bar / ValuePattern string into a safe HTTP(S) URL if valid.
pub fn normalize_browser_url_candidate(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Some(trimmed.to_string());
    }
    if lower.contains("://")
        || lower.starts_with("about:")
        || lower.starts_with("chrome:")
        || lower.starts_with("edge:")
        || lower.starts_with("brave:")
        || lower.starts_with("vivaldi:")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
    {
        return None;
    }
    // Chromium Omnibox often omits `https://` (`github.com/Surfire/Lumen` or `localhost:3000/docs`).
    let host_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
    let authority = &trimmed[..host_end];
    let host = authority.split(':').next().unwrap_or("");
    let looks_like_domain = (host.contains('.')
        && host
            .rsplit('.')
            .next()
            .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())))
        || host.eq_ignore_ascii_case("localhost");
    if !looks_like_domain {
        return None;
    }
    let scheme = if host.eq_ignore_ascii_case("localhost") || host.starts_with("127.") {
        "http://"
    } else {
        "https://"
    };
    Some(format!("{scheme}{trimmed}"))
}

/// Formats a Markdown link `[Title](url)` via [`lumen_domain::browser_tabs::format_markdown_link`],
/// falling back to trimmed plain title when the browser hides background tab URLs.
pub fn format_tab_markdown_or_title(title: &str, url: &str) -> String {
    let clean_url = url.trim();
    if clean_url.is_empty() {
        title.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        format_markdown_link(title, clean_url)
    }
}

#[cfg(windows)]
mod win32_uia {
    use super::{
        BrowserTab, BrowserTabProvider, BrowserTabTarget, PlatformBrowserTab,
        canonical_browser_display_name, is_private_window_title, normalize_browser_url_candidate,
    };
    use anyhow::{Context, Result, bail};
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Foundation::{
        CloseHandle, HANDLE, HWND, LPARAM, RPC_E_CHANGED_MODE, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4};
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
        IUIAutomationSelectionItemPattern, IUIAutomationValuePattern, TreeScope_Descendants,
        UIA_ButtonControlTypeId, UIA_ControlTypePropertyId, UIA_EditControlTypeId,
        UIA_InvokePatternId, UIA_SelectionItemPatternId, UIA_TabItemControlTypeId,
        UIA_ValuePatternId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetWindowLongPtrW,
        GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
        OBJID_CLIENT, SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW, SetForegroundWindow,
        ShowWindow, WM_GETOBJECT, WS_EX_TOOLWINDOW,
    };
    use windows_core::{BOOL, PWSTR};

    const MAX_TABS_PER_WINDOW: usize = 256;
    const MAX_EDIT_CONTROLS_PROBED: usize = 12;

    /// Native zero-extension Win32 UI Automation browser tab provider.
    #[derive(Debug, Default)]
    pub struct Win32UiaBrowserTabProvider;

    struct ComMtaGuard {
        should_uninit: bool,
    }

    impl ComMtaGuard {
        fn enter() -> Option<Self> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Some(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                // Caller thread already initialized COM (e.g. STA/MTA); safe to reuse without uninit.
                Some(Self {
                    should_uninit: false,
                })
            } else {
                None
            }
        }
    }

    impl Drop for ComMtaGuard {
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

    #[derive(Clone, Debug)]
    struct BrowserWindowInfo {
        hwnd: isize,
        browser_name: &'static str,
        window_title: String,
    }

    fn variant_i4(val: i32) -> VARIANT {
        VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_I4,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 { lVal: val },
                }),
            },
        }
    }

    fn is_cloaked(hwnd: HWND) -> bool {
        let mut cloaked: u32 = 0;
        let res = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
        };
        res.is_ok() && cloaked != 0
    }

    fn process_browser_name(pid: u32) -> Option<&'static str> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let _guard = HandleGuard(handle);
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .ok()?;
        if len == 0 {
            return None;
        }
        let exe_path = String::from_utf16_lossy(&buf[..len as usize]);
        canonical_browser_display_name(&exe_path)
    }

    fn enumerate_browser_windows() -> Vec<BrowserWindowInfo> {
        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let out = unsafe { &mut *(lparam.0 as *mut Vec<BrowserWindowInfo>) };
            if hwnd.0.is_null() || !unsafe { IsWindowVisible(hwnd).as_bool() } {
                return BOOL(1);
            }
            if unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } != hwnd {
                return BOOL(1);
            }
            let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 || is_cloaked(hwnd) {
                return BOOL(1);
            }

            let mut class_buf = [0u16; 128];
            let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
            if class_len <= 0 {
                return BOOL(1);
            }
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if !matches!(
                class_name.as_str(),
                "Chrome_WidgetWin_1" | "MozillaWindowClass"
            ) && !class_name.starts_with("HwndWrapper[Arc")
            {
                return BOOL(1);
            }

            let mut title_buf = [0u16; 512];
            let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
            if title_len <= 0 {
                return BOOL(1);
            }
            let window_title = String::from_utf16_lossy(&title_buf[..title_len as usize]);
            // Privacy red line: skip private/incognito windows before opening process or UIA!
            if is_private_window_title(&window_title) {
                return BOOL(1);
            }

            let mut pid: u32 = 0;
            let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if let Some(browser_name) = process_browser_name(pid) {
                out.push(BrowserWindowInfo {
                    hwnd: hwnd.0 as isize,
                    browser_name,
                    window_title,
                });
            }
            BOOL(1)
        }

        let mut windows = Vec::new();
        let ptr = (&raw mut windows) as isize;
        let _ = unsafe { EnumWindows(Some(enum_proc), LPARAM(ptr)) };
        windows
    }

    fn wake_browser_uia(hwnd: HWND) {
        unsafe {
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_GETOBJECT,
                WPARAM(0),
                LPARAM(OBJID_CLIENT.0 as isize),
                SMTO_ABORTIFHUNG,
                80,
                None,
            );
        }
    }

    fn create_uia() -> Result<IUIAutomation> {
        unsafe { CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_ALL) }
            .context("CoCreateInstance(CUIAutomation) failed")
    }

    fn extract_element_url(elem: &IUIAutomationElement) -> Option<String> {
        if let Ok(val_pat) =
            unsafe { elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
            && let Ok(bstr) = unsafe { val_pat.CurrentValue() }
            && let Some(url) = normalize_browser_url_candidate(&bstr.to_string())
        {
            return Some(url);
        }
        if let Ok(help) = unsafe { elem.CurrentHelpText() }
            && let Some(url) = normalize_browser_url_candidate(&help.to_string())
        {
            return Some(url);
        }
        None
    }

    fn read_active_address_bar_url(
        automation: &IUIAutomation,
        root: &IUIAutomationElement,
    ) -> Option<String> {
        let edit_val = variant_i4(UIA_EditControlTypeId.0);
        let cond =
            unsafe { automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &edit_val) }
                .ok()?;
        let edits = unsafe { root.FindAll(TreeScope_Descendants, &cond) }.ok()?;
        let count = unsafe { edits.Length() }.ok()?.max(0) as usize;
        for idx in 0..count.min(MAX_EDIT_CONTROLS_PROBED) {
            let Ok(edit) = (unsafe { edits.GetElement(idx as i32) }) else {
                continue;
            };
            let auto_id = unsafe { edit.CurrentAutomationId() }
                .map(|b| b.to_string().to_ascii_lowercase())
                .unwrap_or_default();
            let name = unsafe { edit.CurrentName() }
                .map(|b| b.to_string().to_lowercase())
                .unwrap_or_default();
            let looks_like_address_bar = auto_id.contains("omnibox")
                || auto_id == "urlbar-input"
                || auto_id.starts_with("view_10")
                || name.contains("address")
                || name.contains("search or enter")
                || name.contains("地址")
                || name.contains("搜索或输入")
                || name.contains("網址")
                || name.contains("url");
            if !looks_like_address_bar {
                continue;
            }
            if let Some(url) = extract_element_url(&edit) {
                return Some(url);
            }
        }
        None
    }

    fn is_tab_selected(elem: &IUIAutomationElement) -> bool {
        if let Ok(sel_pat) = unsafe {
            elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                UIA_SelectionItemPatternId,
            )
        } && let Ok(selected) = unsafe { sel_pat.CurrentIsSelected() }
        {
            return selected.as_bool();
        }
        false
    }

    fn collect_window_tabs(
        automation: &IUIAutomation,
        win: &BrowserWindowInfo,
        window_index: u32,
    ) -> Vec<PlatformBrowserTab> {
        let hwnd = HWND(win.hwnd as *mut c_void);
        wake_browser_uia(hwnd);
        let Ok(root) = (unsafe { automation.ElementFromHandle(hwnd) }) else {
            return Vec::new();
        };
        let tab_type = variant_i4(UIA_TabItemControlTypeId.0);
        let Ok(tab_cond) =
            (unsafe { automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &tab_type) })
        else {
            return Vec::new();
        };
        let Ok(tab_elems) = (unsafe { root.FindAll(TreeScope_Descendants, &tab_cond) }) else {
            return Vec::new();
        };
        let raw_count = unsafe { tab_elems.Length() }.unwrap_or(0).max(0) as usize;
        if raw_count == 0 {
            return Vec::new();
        }

        let active_omnibox_url = read_active_address_bar_url(automation, &root);
        let mut collected = Vec::with_capacity(raw_count.min(MAX_TABS_PER_WINDOW));
        let mut any_selected = false;

        for idx in 0..raw_count.min(MAX_TABS_PER_WINDOW) {
            let Ok(elem) = (unsafe { tab_elems.GetElement(idx as i32) }) else {
                continue;
            };
            let Ok(name_bstr) = (unsafe { elem.CurrentName() }) else {
                continue;
            };
            let title = name_bstr.to_string().trim().to_string();
            if title.is_empty() || is_private_window_title(&title) {
                continue;
            }
            let active = is_tab_selected(&elem);
            any_selected |= active;
            let url = extract_element_url(&elem)
                .or_else(|| active.then(|| active_omnibox_url.clone()).flatten())
                .unwrap_or_default();
            collected.push(PlatformBrowserTab {
                tab: BrowserTab {
                    browser: win.browser_name.to_string(),
                    window_index,
                    tab_index: idx as u32,
                    title,
                    url,
                    active,
                },
                hwnd: win.hwnd,
            });
        }

        if !any_selected && !collected.is_empty() {
            let win_title_lower = win.window_title.to_lowercase();
            if let Some(active_entry) = collected.iter_mut().find(|pt| {
                let t_lower = pt.tab.title.to_lowercase();
                !t_lower.is_empty() && win_title_lower.starts_with(&t_lower)
            }) {
                active_entry.tab.active = true;
                if active_entry.tab.url.is_empty()
                    && let Some(url) = active_omnibox_url
                {
                    active_entry.tab.url = url;
                }
            }
        }

        collected
    }

    fn locate_target_tab_element(
        automation: &IUIAutomation,
        hwnd: HWND,
        target: &BrowserTabTarget,
    ) -> Result<(IUIAutomationElement, IUIAutomationElement)> {
        if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            bail!("target browser window is no longer open");
        }
        let mut title_buf = [0u16; 512];
        let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
        if title_len > 0 {
            let win_title = String::from_utf16_lossy(&title_buf[..title_len as usize]);
            if is_private_window_title(&win_title) {
                bail!("refusing to interact with private/incognito browser window");
            }
        }

        wake_browser_uia(hwnd);
        let root = unsafe { automation.ElementFromHandle(hwnd) }
            .context("ElementFromHandle failed on browser window")?;
        let tab_type = variant_i4(UIA_TabItemControlTypeId.0);
        let tab_cond =
            unsafe { automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &tab_type) }
                .context("CreatePropertyCondition(TabItem) failed")?;
        let tab_elems = unsafe { root.FindAll(TreeScope_Descendants, &tab_cond) }
            .context("FindAll(TabItem) failed")?;
        let count = unsafe { tab_elems.Length() }.unwrap_or(0).max(0) as usize;
        if count == 0 {
            bail!("no UIA TabItem elements exposed by browser window");
        }

        let target_title = target.title.trim();
        // 1. Exact index + exact title match (fast path).
        if (target.tab_index as usize) < count
            && let Ok(cand) = unsafe { tab_elems.GetElement(target.tab_index as i32) }
            && let Ok(name) = unsafe { cand.CurrentName() }
            && name.to_string().trim() == target_title
        {
            return Ok((root, cand));
        }

        // 2. Exact title match across current tab strip (handles shifted indices).
        if !target_title.is_empty() {
            for idx in 0..count.min(MAX_TABS_PER_WINDOW) {
                if let Ok(cand) = unsafe { tab_elems.GetElement(idx as i32) }
                    && let Ok(name) = unsafe { cand.CurrentName() }
                    && name.to_string().trim() == target_title
                {
                    return Ok((root, cand));
                }
            }
        }

        // 3. Fallback to index when title changed (e.g. notification count prefix).
        if (target.tab_index as usize) < count
            && let Ok(cand) = unsafe { tab_elems.GetElement(target.tab_index as i32) }
        {
            return Ok((root, cand));
        }

        bail!("target browser tab is no longer present")
    }

    impl BrowserTabProvider for Win32UiaBrowserTabProvider {
        fn list_open_tabs(&self) -> Vec<PlatformBrowserTab> {
            let Some(_com) = ComMtaGuard::enter() else {
                return Vec::new();
            };
            let Ok(automation) = create_uia() else {
                return Vec::new();
            };
            let windows = enumerate_browser_windows();
            let mut all_tabs = Vec::new();
            for (idx, win) in windows.iter().enumerate() {
                all_tabs.extend(collect_window_tabs(&automation, win, (idx + 1) as u32));
            }
            all_tabs
        }

        fn activate_tab(&self, target: &BrowserTabTarget) -> Result<()> {
            let _com = ComMtaGuard::enter().context("COM initialization failed")?;
            let automation = create_uia()?;
            let hwnd = HWND(target.hwnd as *mut c_void);
            let (_root, tab_elem) = locate_target_tab_element(&automation, hwnd, target)?;

            if unsafe { IsIconic(hwnd).as_bool() } {
                let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
            }
            let _ = unsafe { SetForegroundWindow(hwnd) };

            if let Ok(sel_pat) = unsafe {
                tab_elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
            } && unsafe { sel_pat.Select() }.is_ok()
            {
                let _ = unsafe { SetForegroundWindow(hwnd) };
                return Ok(());
            }

            if let Ok(inv_pat) = unsafe {
                tab_elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            } && unsafe { inv_pat.Invoke() }.is_ok()
            {
                let _ = unsafe { SetForegroundWindow(hwnd) };
                return Ok(());
            }

            bail!("browser TabItem does not support SelectionItemPattern or InvokePattern")
        }

        fn close_tab(&self, target: &BrowserTabTarget) -> Result<()> {
            let _com = ComMtaGuard::enter().context("COM initialization failed")?;
            let automation = create_uia()?;
            let hwnd = HWND(target.hwnd as *mut c_void);
            let (_root, tab_elem) = locate_target_tab_element(&automation, hwnd, target)?;

            // Locate the TabItem's child Close button via UIA InvokePattern (never send blind Ctrl+W).
            let btn_type = variant_i4(UIA_ButtonControlTypeId.0);
            let btn_cond =
                unsafe { automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &btn_type) }
                    .context("CreatePropertyCondition(Button) failed")?;
            let buttons = unsafe { tab_elem.FindAll(TreeScope_Descendants, &btn_cond) }
                .context("FindAll(Button) on TabItem failed")?;
            let count = unsafe { buttons.Length() }.unwrap_or(0).max(0) as usize;

            // Prefer button whose Name/AutomationId indicates Close, falling back to last button in TabItem.
            let mut fallback_invoke: Option<IUIAutomationInvokePattern> = None;
            for idx in 0..count.min(8) {
                let Ok(btn) = (unsafe { buttons.GetElement(idx as i32) }) else {
                    continue;
                };
                let Ok(inv) = (unsafe {
                    btn.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                }) else {
                    continue;
                };
                let name = unsafe { btn.CurrentName() }
                    .map(|b| b.to_string().to_lowercase())
                    .unwrap_or_default();
                let auto_id = unsafe { btn.CurrentAutomationId() }
                    .map(|b| b.to_string().to_lowercase())
                    .unwrap_or_default();
                if name.contains("close")
                    || name.contains("关闭")
                    || name.contains("關閉")
                    || auto_id.contains("close")
                {
                    unsafe { inv.Invoke() }.context("UIA Close button Invoke failed")?;
                    return Ok(());
                }
                fallback_invoke = Some(inv);
            }

            if let Some(inv) = fallback_invoke {
                unsafe { inv.Invoke() }.context("UIA TabItem button Invoke failed")?;
                return Ok(());
            }

            bail!("browser TabItem does not expose a UIA Close button")
        }

        fn resolve_tab_url(&self, target: &BrowserTabTarget) -> Option<String> {
            let trimmed = target.url.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
            let _com = ComMtaGuard::enter()?;
            let automation = create_uia().ok()?;
            let hwnd = HWND(target.hwnd as *mut c_void);
            let (root, tab_elem) = locate_target_tab_element(&automation, hwnd, target).ok()?;
            if let Some(url) = extract_element_url(&tab_elem) {
                return Some(url);
            }
            if is_tab_selected(&tab_elem) {
                return read_active_address_bar_url(&automation, &root);
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct MockTabProvider {
        tabs: Mutex<Vec<PlatformBrowserTab>>,
        calls: AtomicUsize,
        activated: Mutex<Vec<String>>,
        closed: Mutex<Vec<String>>,
    }

    impl MockTabProvider {
        fn new(tabs: Vec<PlatformBrowserTab>) -> Self {
            Self {
                tabs: Mutex::new(tabs),
                calls: AtomicUsize::new(0),
                activated: Mutex::new(Vec::new()),
                closed: Mutex::new(Vec::new()),
            }
        }
    }

    impl BrowserTabProvider for MockTabProvider {
        fn list_open_tabs(&self) -> Vec<PlatformBrowserTab> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.tabs.lock().unwrap().clone()
        }

        fn activate_tab(&self, target: &BrowserTabTarget) -> Result<()> {
            self.activated.lock().unwrap().push(target.row_id.clone());
            Ok(())
        }

        fn close_tab(&self, target: &BrowserTabTarget) -> Result<()> {
            self.closed.lock().unwrap().push(target.row_id.clone());
            self.tabs
                .lock()
                .unwrap()
                .retain(|pt| pt.row_id() != target.row_id);
            Ok(())
        }

        fn resolve_tab_url(&self, target: &BrowserTabTarget) -> Option<String> {
            let trimmed = target.url.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
    }

    fn ptab(
        hwnd: isize,
        browser: &str,
        win: u32,
        idx: u32,
        title: &str,
        url: &str,
        active: bool,
    ) -> PlatformBrowserTab {
        PlatformBrowserTab {
            tab: BrowserTab {
                browser: browser.to_string(),
                window_index: win,
                tab_index: idx,
                title: title.to_string(),
                url: url.to_string(),
                active,
            },
            hwnd,
        }
    }

    #[test]
    fn canonical_browser_names_and_url_normalization_cover_supported_browsers() {
        assert_eq!(
            canonical_browser_display_name(
                r"C:\Program Files\Google\Chrome\Application\chrome.exe"
            ),
            Some("Google Chrome")
        );
        assert_eq!(
            canonical_browser_display_name("MSEDGE.EXE"),
            Some("Microsoft Edge")
        );
        assert_eq!(canonical_browser_display_name("brave.exe"), Some("Brave"));
        assert_eq!(
            canonical_browser_display_name("vivaldi.exe"),
            Some("Vivaldi")
        );
        assert_eq!(canonical_browser_display_name("Arc.exe"), Some("Arc"));
        assert_eq!(
            canonical_browser_display_name("firefox.exe"),
            Some("Firefox")
        );
        assert_eq!(canonical_browser_display_name("notepad.exe"), None);

        assert_eq!(
            normalize_browser_url_candidate("https://github.com/Surfire/Lumen"),
            Some("https://github.com/Surfire/Lumen".to_string())
        );
        assert_eq!(
            normalize_browser_url_candidate("github.com/Surfire/Lumen/pulls"),
            Some("https://github.com/Surfire/Lumen/pulls".to_string())
        );
        assert_eq!(
            normalize_browser_url_candidate("localhost:5173/dashboard"),
            Some("http://localhost:5173/dashboard".to_string())
        );
        assert_eq!(normalize_browser_url_candidate("chrome://settings"), None);
        assert_eq!(normalize_browser_url_candidate("edge://flags"), None);
        assert_eq!(normalize_browser_url_candidate("javascript:alert(1)"), None);
        assert_eq!(
            normalize_browser_url_candidate("just some search words"),
            None
        );
    }

    #[test]
    fn five_second_ttl_cache_skips_private_tabs_and_caps_main_search_blending() {
        let provider = MockTabProvider::new(vec![
            ptab(
                1001,
                "Google Chrome",
                1,
                0,
                "Surfire/Lumen: Cross-platform native launcher",
                "https://github.com/Surfire/Lumen",
                true,
            ),
            ptab(
                1001,
                "Google Chrome",
                1,
                1,
                "Lumen Release Checklist #167",
                "https://github.com/Surfire/Lumen/issues/167",
                false,
            ),
            ptab(
                1001,
                "Google Chrome",
                1,
                2,
                "Lumen Benchmarks",
                "https://github.com/Surfire/Lumen/actions",
                false,
            ),
            ptab(
                2002,
                "Microsoft Edge",
                2,
                0,
                "Secret Payroll - [InPrivate]",
                "https://payroll.internal.example",
                true,
            ),
            ptab(
                3003,
                "Firefox",
                3,
                0,
                "无痕浏览 - 内部文档",
                "https://private.internal.example",
                true,
            ),
        ]);
        let cache = BrowserTabCache::new();

        // Cold cache returns None on hot-path `try_search_cached` without calling provider.
        assert!(cache.try_search_cached("lumen", 10, false, 1_000).is_none());
        assert_eq!(provider.calls.load(Ordering::SeqCst), 0);

        // Background `search_or_refresh` populates snapshot at t=1000ms and excludes InPrivate/无痕.
        let explicit = cache.search_or_refresh(&provider, "", 10, false, 1_000);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(explicit.len(), 3);
        assert!(
            explicit
                .iter()
                .all(|r| !is_private_window_title(&r.entry.tab.title))
        );

        // Main-search blending within 5s TTL (`t=5_999ms`) hits memory cache (0 extra provider calls)
        // and caps results to MAIN_SEARCH_MAX_TAB_HITS (2).
        let blended = cache
            .try_search_cached("lumen", 10, true, 5_999)
            .expect("cache must remain fresh at +4999ms");
        assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
        assert_eq!(blended.len(), MAIN_SEARCH_MAX_TAB_HITS);
        assert_eq!(blended[0].entry.hwnd, 1001);

        // At t=6_001ms (> 5000ms TTL), hot-path `try_search_cached` reports stale (`None`),
        // and background `search_or_refresh` re-queries provider once.
        assert!(cache.try_search_cached("lumen", 10, true, 6_001).is_none());
        let refreshed = cache.search_or_refresh(&provider, "checklist", 10, false, 6_001);
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        assert_eq!(refreshed.len(), 1);
        assert_eq!(refreshed[0].entry.tab.title, "Lumen Release Checklist #167");

        // Markdown formatting escapes brackets/parens and gracefully falls back when URL is empty.
        assert_eq!(
            format_tab_markdown_or_title(
                "[Lumen] PR (Draft)",
                "https://github.com/Surfire/Lumen/pull/167"
            ),
            "[\\[Lumen\\] PR (Draft)](https://github.com/Surfire/Lumen/pull/167)"
        );
        assert_eq!(
            format_tab_markdown_or_title("  Background   Tab  ", ""),
            "Background Tab"
        );
    }
}
