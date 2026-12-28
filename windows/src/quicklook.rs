//! Windows QuickLook-style Spacebar preview trigger for Explorer and Desktop file lists.

use anyhow::Result;
use std::path::PathBuf;

/// Returns `true` when `class` is a Windows Desktop shell host window class.
pub fn is_desktop_shell_class(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

/// Returns `true` when `class` is a Windows File Explorer window class.
pub fn is_explorer_window_class(class: &str) -> bool {
    matches!(class, "CabinetWClass" | "ExploreWClass")
}

/// Pure classifier determining whether a Spacebar press in `fg_class` with focused control
/// `focus_class` targets an Explorer/Desktop file list rather than text editing, dialogs,
/// menus, or Win11 modern input bridges.
pub fn is_quicklook_file_list_focus(fg_class: &str, focus_class: &str, in_menu_mode: bool) -> bool {
    if in_menu_mode {
        return false;
    }
    let valid_fg = is_explorer_window_class(fg_class) || is_desktop_shell_class(fg_class);
    if !valid_fg {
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

/// Returns `true` when an ancestor window class inside File Explorer belongs to address bars,
/// search boxes, navigation trees, or text inputs rather than the file list pane.
pub fn is_disallowed_explorer_ancestor_class(class: &str) -> bool {
    matches!(
        class,
        "ReBarWindow32"
            | "Address Band Root"
            | "TravelBand"
            | "UniversalSearchBand"
            | "SearchEditBoxWrapperClass"
            | "Search Box"
            | "Edit"
            | "ComboBox"
            | "SysTreeView32"
            | "ProperTreeHost"
            | "NavPane"
            | "WorkerW"
    )
}

/// Returns `true` when `vk_code`/`scan_code` represents a Spacebar press in `WH_KEYBOARD_LL`,
/// covering both physical `VK_SPACE` (`0x20`) and RDP/IME `VK_PACKET` (`0xE7`) delivering `' '` (`0x20`).
pub fn is_quicklook_space_key(vk_code: u32, scan_code: u32) -> bool {
    vk_code == 0x20 || is_quicklook_packet_space(vk_code, scan_code)
}

/// Returns `true` when `vk_code`/`scan_code` is a `VK_PACKET` (`0xE7`) Unicode space (`' '`, `0x20`)
/// emitted by RDP clients in Unicode keyboard mode.
pub fn is_quicklook_packet_space(vk_code: u32, scan_code: u32) -> bool {
    vk_code == 0xE7 && scan_code == 0x20
}

/// Resolves the currently selected file or folder path from the active Explorer or Desktop
/// window (`fg_hwnd`) without triggering cloud placeholder hydration.
pub fn resolve_quicklook_selected_path(fg_hwnd: isize) -> Option<PathBuf> {
    resolve_quicklook_selected_path_for_tab(fg_hwnd, 0)
}

/// Resolves the currently selected file or folder path from a specific Explorer tab (`active_tab_hwnd`)
/// or Desktop window (`fg_hwnd`) without triggering cloud placeholder hydration.
pub fn resolve_quicklook_selected_path_for_tab(
    fg_hwnd: isize,
    active_tab_hwnd: isize,
) -> Option<PathBuf> {
    resolve_quicklook_selected_paths_for_tab(fg_hwnd, active_tab_hwnd)
        .into_iter()
        .next()
}

/// Resolves the full ordered multi-selection snapshot from a specific Explorer tab (`active_tab_hwnd`)
/// or Desktop window (`fg_hwnd`) without triggering cloud placeholder hydration.
pub fn resolve_quicklook_selected_paths_for_tab(
    fg_hwnd: isize,
    active_tab_hwnd: isize,
) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        win32::resolve_quicklook_selected_paths_for_tab(fg_hwnd, active_tab_hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = (fg_hwnd, active_tab_hwnd);
        Vec::new()
    }
}

/// Maps `VK_UP` / `VK_DOWN` to a QuickLook continuous-browse delta (`-1` / `+1`).
pub fn is_quicklook_nav_key(vk_code: u32) -> Option<i32> {
    match vk_code {
        0x26 => Some(-1), // VK_UP
        0x28 => Some(1),  // VK_DOWN
        _ => None,
    }
}

/// Updates hook-side state of the floating QuickLook window so `Space`, `Esc`, and `Up`/`Down`
/// operate cleanly when Explorer holds foreground or focus is inside an embedded iframe.
pub fn set_quicklook_floating_preview_state(floating_hwnd: isize, active_from_explorer: bool) {
    set_quicklook_floating_preview_state_with_owner(floating_hwnd, 0, active_from_explorer);
}

/// Updates hook-side state including the originating Explorer/Desktop owner `HWND`.
pub fn set_quicklook_floating_preview_state_with_owner(
    floating_hwnd: isize,
    owner_hwnd: isize,
    active_from_explorer: bool,
) {
    #[cfg(windows)]
    win32::set_floating_preview_state(floating_hwnd, owner_hwnd, active_from_explorer);
    #[cfg(not(windows))]
    let _ = (floating_hwnd, owner_hwnd, active_from_explorer);
}

/// Configures the optional `WM_APP` message posted for Up/Down QuickLook navigation.
pub fn set_quicklook_nav_message(nav_msg: u32) {
    #[cfg(windows)]
    win32::set_nav_message(nav_msg);
    #[cfg(not(windows))]
    let _ = nav_msg;
}

/// Configures feature flags and FAYT wakeup message on the unified Explorer keyboard hook.
/// The hook is installed iff `quicklook_enabled || fayt_enabled` (zero hook when both are off).
pub fn set_hook_features(quicklook_enabled: bool, fayt_enabled: bool, fayt_msg: u32) {
    #[cfg(windows)]
    win32::set_hook_features(quicklook_enabled, fayt_enabled, fayt_msg);
    #[cfg(not(windows))]
    let _ = (quicklook_enabled, fayt_enabled, fayt_msg);
}

/// Drains buffered Find-As-You-Type burst characters captured for `(fg_hwnd, tab_hwnd)` while
/// the launcher window wakes up.
pub fn take_fayt_burst(fg_hwnd: isize, tab_hwnd: isize) -> String {
    #[cfg(windows)]
    {
        win32::take_fayt_burst(fg_hwnd, tab_hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = (fg_hwnd, tab_hwnd);
        String::new()
    }
}

/// Clears any pending Find-As-You-Type burst buffer (called on dismiss or focus change).
pub fn clear_fayt_burst() {
    #[cfg(windows)]
    win32::clear_fayt_burst();
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
struct SpaceInterceptGuard {
    active: std::sync::atomic::AtomicBool,
    pressed_ms: std::sync::atomic::AtomicU64,
    verify_physical_down: std::sync::atomic::AtomicBool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl SpaceInterceptGuard {
    const MAX_HOLD_MS: u64 = 1500;

    const fn new() -> Self {
        Self {
            active: std::sync::atomic::AtomicBool::new(false),
            pressed_ms: std::sync::atomic::AtomicU64::new(0),
            verify_physical_down: std::sync::atomic::AtomicBool::new(true),
        }
    }

    fn clear(&self) {
        self.active
            .store(false, std::sync::atomic::Ordering::Release);
    }

    fn arm(&self, now_ms: u64, is_packet: bool) {
        self.pressed_ms
            .store(now_ms, std::sync::atomic::Ordering::Release);
        self.verify_physical_down
            .store(!is_packet, std::sync::atomic::Ordering::Release);
        self.active
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn should_suppress_repeat(&self, now_ms: u64, key_still_down: bool) -> bool {
        if !self.active.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        let pressed_at = self.pressed_ms.load(std::sync::atomic::Ordering::Acquire);
        let verify_physical = self
            .verify_physical_down
            .load(std::sync::atomic::Ordering::Acquire);
        if now_ms.saturating_sub(pressed_at) >= Self::MAX_HOLD_MS
            || (verify_physical && !key_still_down)
        {
            self.active
                .store(false, std::sync::atomic::Ordering::Release);
            return false;
        }
        true
    }
}

// WH_KEYBOARD_LL is delivered on the installing (shell) thread. Keep the actual
// request here so a delayed or unsolicited WM_APP cannot nominate a selection.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ProbeOwner {
    pub hwnd: isize,
    pub pid: u32,
    pub tab: isize,
}

#[cfg(any(windows, test))]
thread_local! {
    static PENDING: std::cell::Cell<(usize, Option<ProbeOwner>)> = const { std::cell::Cell::new((0, None)) };
}

#[cfg(any(windows, test))]
fn begin_probe(owner: ProbeOwner) -> usize {
    let next = PENDING.get().0.wrapping_add(1).max(1);
    PENDING.set((next, Some(owner)));
    next
}

#[cfg(any(windows, test))]
pub(crate) fn cancel_probe() {
    PENDING.set((PENDING.get().0, None));
}

#[cfg(any(windows, test))]
pub(crate) fn probe_owner(generation: usize) -> Option<ProbeOwner> {
    let (current, owner) = PENDING.get();
    owner.filter(|_| generation == current)
}

#[cfg(any(windows, test))]
pub(crate) fn finish_probe(
    generation: usize,
    foreground: Option<ProbeOwner>,
) -> Option<ProbeOwner> {
    let owner = probe_owner(generation)?;
    cancel_probe();
    (foreground == Some(owner)).then_some(owner)
}

#[cfg(windows)]
pub(crate) use win32::current_owner;

/// Low-level `WH_KEYBOARD_LL` hook guarding Spacebar QuickLook activation in Explorer & Desktop.
#[derive(Debug, Default)]
pub struct QuickLookHook {
    #[cfg(windows)]
    hhook: isize,
}

impl QuickLookHook {
    /// Creates an uninstalled `QuickLookHook`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when the global low-level keyboard hook is currently installed.
    pub fn is_installed(&self) -> bool {
        #[cfg(windows)]
        {
            self.hhook != 0
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Installs the `WH_KEYBOARD_LL` hook posting `trigger_msg` to `target_hwnd`.
    pub fn install(&mut self, target_hwnd: isize, trigger_msg: u32) -> Result<()> {
        #[cfg(windows)]
        {
            self.uninstall();
            let raw_hook = win32::install_hook(target_hwnd, trigger_msg)?;
            self.hhook = raw_hook;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = (target_hwnd, trigger_msg);
            anyhow::bail!("QuickLook global keyboard hook is only supported on Windows")
        }
    }

    /// Uninstalls the hook if active and resets hook state.
    pub fn uninstall(&mut self) {
        #[cfg(windows)]
        {
            if self.hhook != 0 {
                win32::uninstall_hook(self.hhook);
                self.hhook = 0;
            }
        }
    }
}

impl Drop for QuickLookHook {
    fn drop(&mut self) {
        self.uninstall();
    }
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::mem::size_of;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::time::Instant;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        VK_SPACE, VK_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, FindWindowExW, GA_PARENT, GA_ROOT, GUI_INMENUMODE, GUI_POPUPMENUMODE,
        GUI_SYSTEMMENUMODE, GUITHREADINFO, GetAncestor, GetClassNameW, GetForegroundWindow,
        GetGUIThreadInfo, GetWindowThreadProcessId, HHOOK, IsChild, IsWindowVisible,
        KBDLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL,
        WM_KEYDOWN, WM_KEYUP, WM_SYSKEYUP,
    };
    use windows_core::{PCWSTR, w};

    static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TRIGGER_MSG: AtomicU32 = AtomicU32::new(0);
    static HOOK_NAV_MSG: AtomicU32 = AtomicU32::new(0);
    static HOOK_FAYT_MSG: AtomicU32 = AtomicU32::new(0);
    static QUICKLOOK_ENABLED: AtomicBool = AtomicBool::new(true);
    static FAYT_ENABLED: AtomicBool = AtomicBool::new(false);
    static FLOATING_PREVIEW_HWND: AtomicIsize = AtomicIsize::new(0);
    static FLOATING_PREVIEW_OWNER_HWND: AtomicIsize = AtomicIsize::new(0);
    static FLOATING_PREVIEW_FROM_EXPLORER: AtomicBool = AtomicBool::new(false);
    static HOOK_EPOCH: OnceLock<Instant> = OnceLock::new();
    static INTERCEPTED_SPACE: SpaceInterceptGuard = SpaceInterceptGuard::new();

    thread_local! {
        static FAYT_BURST: std::cell::RefCell<crate::explorer_fayt::TypeaheadBuffer> =
            const { std::cell::RefCell::new(crate::explorer_fayt::TypeaheadBuffer::new()) };
    }

    pub(super) fn set_hook_features(quicklook_enabled: bool, fayt_enabled: bool, fayt_msg: u32) {
        QUICKLOOK_ENABLED.store(quicklook_enabled, Ordering::Release);
        FAYT_ENABLED.store(fayt_enabled, Ordering::Release);
        if fayt_msg != 0 {
            HOOK_FAYT_MSG.store(fayt_msg, Ordering::Release);
        }
        if !fayt_enabled {
            clear_fayt_burst();
        }
    }

    pub(super) fn take_fayt_burst(fg_hwnd: isize, tab_hwnd: isize) -> String {
        FAYT_BURST.with(|cell| {
            cell.borrow_mut()
                .take_for((fg_hwnd, tab_hwnd), Instant::now())
        })
    }

    pub(super) fn clear_fayt_burst() {
        FAYT_BURST.with(|cell| cell.borrow_mut().clear());
    }

    pub(super) fn set_floating_preview_state(
        floating_hwnd: isize,
        owner_hwnd: isize,
        active_from_explorer: bool,
    ) {
        FLOATING_PREVIEW_HWND.store(floating_hwnd, Ordering::Release);
        FLOATING_PREVIEW_OWNER_HWND.store(owner_hwnd, Ordering::Release);
        FLOATING_PREVIEW_FROM_EXPLORER.store(active_from_explorer, Ordering::Release);
    }

    pub(super) fn set_nav_message(nav_msg: u32) {
        HOOK_NAV_MSG.store(nav_msg, Ordering::Release);
    }

    fn monotonic_ms() -> u64 {
        let epoch = HOOK_EPOCH.get_or_init(Instant::now);
        u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    pub(super) fn install_hook(target_hwnd: isize, trigger_msg: u32) -> Result<isize> {
        anyhow::ensure!(target_hwnd != 0, "target_hwnd must be non-zero");
        anyhow::ensure!(trigger_msg != 0, "trigger_msg must be non-zero");

        HOOK_TARGET_HWND.store(target_hwnd, Ordering::Release);
        HOOK_TRIGGER_MSG.store(trigger_msg, Ordering::Release);
        INTERCEPTED_SPACE.clear();

        let hmod = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        let hhook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), hmod, 0) }
            .map_err(|err| anyhow::anyhow!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {err}"))?;
        let raw = hhook.0 as isize;
        HOOK_HANDLE.store(raw, Ordering::Release);
        Ok(raw)
    }

    pub(super) fn uninstall_hook(raw_hook: isize) {
        cancel_probe();
        clear_fayt_burst();
        if raw_hook != 0 {
            let _ = unsafe { UnhookWindowsHookEx(HHOOK(raw_hook as *mut core::ffi::c_void)) };
        }
        HOOK_HANDLE.store(0, Ordering::Release);
        HOOK_TARGET_HWND.store(0, Ordering::Release);
        HOOK_TRIGGER_MSG.store(0, Ordering::Release);
        HOOK_NAV_MSG.store(0, Ordering::Release);
        HOOK_FAYT_MSG.store(0, Ordering::Release);
        FLOATING_PREVIEW_HWND.store(0, Ordering::Release);
        FLOATING_PREVIEW_OWNER_HWND.store(0, Ordering::Release);
        FLOATING_PREVIEW_FROM_EXPLORER.store(false, Ordering::Release);
        INTERCEPTED_SPACE.clear();
    }

    fn current_hook() -> Option<HHOOK> {
        let raw = HOOK_HANDLE.load(Ordering::Acquire);
        (raw != 0).then_some(HHOOK(raw as *mut core::ffi::c_void))
    }

    fn window_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    fn has_shelldll_defview_child(hwnd: HWND) -> bool {
        unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }.is_ok()
    }

    fn active_explorer_tab_hwnd(fg_hwnd: HWND) -> Option<HWND> {
        let mut prev: Option<HWND> = None;
        let mut first_tab: Option<HWND> = None;
        while let Ok(tab) = unsafe {
            FindWindowExW(
                Some(fg_hwnd),
                prev,
                w!("ShellTabWindowClass"),
                PCWSTR::null(),
            )
        } {
            if tab.0.is_null() {
                break;
            }
            if unsafe { IsWindowVisible(tab).as_bool() } {
                return Some(tab);
            }
            if first_tab.is_none() {
                first_tab = Some(tab);
            }
            prev = Some(tab);
        }
        first_tab
    }

    fn query_active_gui_thread_info(fg_hwnd: HWND, fg_class: &str) -> Option<GUITHREADINFO> {
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetGUIThreadInfo(0, &mut gui) }.is_ok() && !gui.hwndFocus.is_invalid() {
            return Some(gui);
        }

        if is_explorer_window_class(fg_class)
            && let Some(tab_hwnd) = active_explorer_tab_hwnd(fg_hwnd)
        {
            let tab_tid = unsafe { GetWindowThreadProcessId(tab_hwnd, None) };
            if tab_tid != 0 {
                let mut tab_gui = GUITHREADINFO {
                    cbSize: size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetGUIThreadInfo(tab_tid, &mut tab_gui) }.is_ok()
                    && !tab_gui.hwndFocus.is_invalid()
                {
                    return Some(tab_gui);
                }
            }
        }

        let tid = unsafe { GetWindowThreadProcessId(fg_hwnd, None) };
        if tid == 0 {
            return None;
        }
        let mut fallback_gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetGUIThreadInfo(tid, &mut fallback_gui) }
            .is_ok()
            .then_some(fallback_gui)
    }

    fn focused_explorer_tab_hwnd(fg_hwnd: HWND, focus_hwnd: HWND) -> Option<HWND> {
        let mut cur = focus_hwnd;
        for _ in 0..12 {
            if cur.is_invalid() || cur == fg_hwnd {
                break;
            }
            if window_class_name(cur) == "ShellTabWindowClass" {
                return Some(cur);
            }
            cur = unsafe { GetAncestor(cur, GA_PARENT) };
        }
        None
    }

    fn has_disallowed_explorer_ancestor(fg_hwnd: HWND, focus_hwnd: HWND) -> bool {
        let mut cur = focus_hwnd;
        for _ in 0..8 {
            let parent = unsafe { GetAncestor(cur, GA_PARENT) };
            if parent.is_invalid() || parent == fg_hwnd {
                break;
            }
            let parent_class = window_class_name(parent);
            if is_disallowed_explorer_ancestor_class(&parent_class) {
                return true;
            }
            cur = parent;
        }
        false
    }

    fn has_fayt_disallowed_explorer_ancestor(fg_hwnd: HWND, focus_hwnd: HWND) -> bool {
        let mut cur = focus_hwnd;
        for _ in 0..12 {
            let parent = unsafe { GetAncestor(cur, GA_PARENT) };
            if parent.is_invalid() || parent == fg_hwnd {
                break;
            }
            let parent_class = window_class_name(parent);
            if crate::explorer_fayt::is_fayt_disallowed_ancestor_class(&parent_class) {
                return true;
            }
            cur = parent;
        }
        false
    }

    pub(crate) fn current_owner(hwnd: isize) -> Option<ProbeOwner> {
        let target = HWND(hwnd as *mut _);
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(target, Some(&mut pid)) };
        if pid == 0 {
            return None;
        }
        let tab = active_explorer_tab_hwnd(target).map_or(0, |h| h.0 as isize);
        Some(ProbeOwner { hwnd, pid, tab })
    }

    pub(super) fn resolve_quicklook_selected_paths_for_tab(
        fg_hwnd: isize,
        active_tab_hwnd: isize,
    ) -> Vec<PathBuf> {
        if fg_hwnd == 0 {
            return Vec::new();
        }
        let hwnd = HWND(fg_hwnd as *mut core::ffi::c_void);
        let class = window_class_name(hwnd);
        if is_explorer_window_class(&class) {
            crate::selection::query_explorer_selected_paths_for_tab(fg_hwnd, active_tab_hwnd)
        } else if is_desktop_shell_class(&class) && has_shelldll_defview_child(hwnd) {
            crate::selection::query_desktop_selected_paths()
        } else {
            Vec::new()
        }
    }

    #[inline]
    fn modifier_state() -> (bool, bool, bool, bool) {
        unsafe {
            let ctrl = GetAsyncKeyState(VK_CONTROL.0 as i32) < 0;
            let alt = GetAsyncKeyState(VK_MENU.0 as i32) < 0;
            let shift = GetAsyncKeyState(VK_SHIFT.0 as i32) < 0;
            let win =
                GetAsyncKeyState(VK_LWIN.0 as i32) < 0 || GetAsyncKeyState(VK_RWIN.0 as i32) < 0;
            (ctrl, alt, win, shift)
        }
    }

    unsafe extern "system" fn keyboard_hook_proc(
        ncode: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let hook = current_hook();
        if ncode < 0 || lparam.0 == 0 {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let msg = wparam.0 as u32;

        if msg == WM_KEYUP || msg == WM_SYSKEYUP {
            if is_quicklook_space_key(kb.vkCode, kb.scanCode) {
                INTERCEPTED_SPACE.clear();
            }
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        if msg != WM_KEYDOWN {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let (ctrl, alt, win, shift) = modifier_state();
        if ctrl || alt || win {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let preview_open = FLOATING_PREVIEW_FROM_EXPLORER.load(Ordering::Acquire);

        // Explorer Find-As-You-Type (Listary-style) branch: printable A-Z/0-9 only,
        // strict Explorer file-list allowlist + Win11 XAML/caret/menu/UIPI guards.
        if FAYT_ENABLED.load(Ordering::Acquire)
            && !preview_open
            && let Some(ch) = crate::explorer_fayt::classify_fayt_key(
                kb.vkCode, kb.flags.0, ctrl, alt, win, shift,
            )
        {
            let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
            let fayt_msg = HOOK_FAYT_MSG.load(Ordering::Acquire);
            if target_raw != 0 && fayt_msg != 0 {
                let fg_hwnd = unsafe { GetForegroundWindow() };
                if !fg_hwnd.is_invalid() {
                    let fg_class = window_class_name(fg_hwnd);
                    if is_explorer_window_class(&fg_class)
                        && crate::explorer_fayt::is_explorer_uipi_accessible(fg_hwnd.0 as isize)
                        && let Some(gui) = query_active_gui_thread_info(fg_hwnd, &fg_class)
                    {
                        let in_menu_mode = gui.flags.contains(GUI_INMENUMODE)
                            || gui.flags.contains(GUI_POPUPMENUMODE)
                            || gui.flags.contains(GUI_SYSTEMMENUMODE)
                            || !gui.hwndMenuOwner.is_invalid();
                        let has_caret = !gui.hwndCaret.is_invalid();
                        let focus_class = if gui.hwndFocus.is_invalid() {
                            String::new()
                        } else {
                            window_class_name(gui.hwndFocus)
                        };
                        let disallowed_ancestor = !gui.hwndFocus.is_invalid()
                            && has_fayt_disallowed_explorer_ancestor(fg_hwnd, gui.hwndFocus);
                        if crate::explorer_fayt::is_fayt_focus_eligible(
                            &fg_class,
                            &focus_class,
                            in_menu_mode,
                            has_caret,
                            disallowed_ancestor,
                        ) {
                            let tab = focused_explorer_tab_hwnd(fg_hwnd, gui.hwndFocus)
                                .or_else(|| active_explorer_tab_hwnd(fg_hwnd))
                                .map_or(0, |h| h.0 as isize);
                            let fg_raw = fg_hwnd.0 as isize;
                            let accepted = FAYT_BURST.with(|cell| {
                                cell.borrow_mut().push((fg_raw, tab), ch, Instant::now())
                            });
                            if accepted
                                && unsafe {
                                    PostMessageW(
                                        Some(HWND(target_raw as *mut core::ffi::c_void)),
                                        fayt_msg,
                                        WPARAM(fg_raw as usize),
                                        LPARAM(tab),
                                    )
                                }
                                .is_ok()
                            {
                                return LRESULT(1);
                            }
                        }
                    }
                }
            }
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        if shift || !QUICKLOOK_ENABLED.load(Ordering::Acquire) {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let is_space = is_quicklook_space_key(kb.vkCode, kb.scanCode);
        let is_escape = kb.vkCode == VK_ESCAPE.0 as u32;
        let nav_delta = if kb.vkCode == VK_UP.0 as u32 {
            Some(-1i32)
        } else if kb.vkCode == VK_DOWN.0 as u32 {
            Some(1i32)
        } else {
            None
        };
        if !is_space && !is_escape && nav_delta.is_none() {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        if is_escape && !preview_open {
            // Escape during the STA query cancels this preview but still belongs to Explorer.
            cancel_probe();
        }
        if (is_escape || nav_delta.is_some()) && !preview_open {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let now_ms = monotonic_ms();
        let is_packet = is_quicklook_packet_space(kb.vkCode, kb.scanCode);
        if is_space {
            let space_still_down = !is_packet && unsafe { GetAsyncKeyState(VK_SPACE.0 as i32) < 0 };
            if INTERCEPTED_SPACE.should_suppress_repeat(now_ms, space_still_down) {
                return LRESULT(1);
            }
        }

        let fg_hwnd = unsafe { GetForegroundWindow() };
        if fg_hwnd.is_invalid() {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
        let trigger_msg = HOOK_TRIGGER_MSG.load(Ordering::Acquire);
        if preview_open {
            let ph_raw = FLOATING_PREVIEW_HWND.load(Ordering::Acquire);
            let owner_raw = FLOATING_PREVIEW_OWNER_HWND.load(Ordering::Acquire);
            let in_floating = ph_raw != 0 && {
                let ph = HWND(ph_raw as *mut core::ffi::c_void);
                fg_hwnd == ph
                    || unsafe { GetAncestor(fg_hwnd, GA_ROOT) } == ph
                    || unsafe { IsChild(ph, fg_hwnd).as_bool() }
            };
            let in_owner = owner_raw != 0 && {
                let oh = HWND(owner_raw as *mut core::ffi::c_void);
                fg_hwnd == oh || unsafe { GetAncestor(fg_hwnd, GA_ROOT) } == oh
            };
            if let Some(delta) = nav_delta {
                let nav_msg = HOOK_NAV_MSG.load(Ordering::Acquire);
                if (in_floating || in_owner)
                    && target_raw != 0
                    && nav_msg != 0
                    && unsafe {
                        PostMessageW(
                            Some(HWND(target_raw as *mut core::ffi::c_void)),
                            nav_msg,
                            WPARAM(delta as isize as usize),
                            LPARAM(owner_raw),
                        )
                    }
                    .is_ok()
                {
                    return LRESULT(1);
                }
                return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
            }
            if in_floating {
                if target_raw != 0
                    && trigger_msg != 0
                    && unsafe {
                        PostMessageW(
                            Some(HWND(target_raw as *mut core::ffi::c_void)),
                            trigger_msg,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    }
                    .is_ok()
                {
                    if is_space {
                        INTERCEPTED_SPACE.arm(now_ms, is_packet);
                    }
                    return LRESULT(1);
                }
                return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
            }
        }
        if nav_delta.is_some() {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let fg_class = window_class_name(fg_hwnd);
        let valid_fg = is_explorer_window_class(&fg_class)
            || (is_desktop_shell_class(&fg_class) && has_shelldll_defview_child(fg_hwnd));
        if !valid_fg {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let Some(gui) = query_active_gui_thread_info(fg_hwnd, &fg_class) else {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        };

        let in_menu_mode = gui.flags.contains(GUI_INMENUMODE)
            || gui.flags.contains(GUI_POPUPMENUMODE)
            || gui.flags.contains(GUI_SYSTEMMENUMODE)
            || !gui.hwndMenuOwner.is_invalid();
        if in_menu_mode || !gui.hwndCaret.is_invalid() {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        if is_escape {
            if target_raw != 0
                && trigger_msg != 0
                && unsafe {
                    PostMessageW(
                        Some(HWND(target_raw as *mut core::ffi::c_void)),
                        trigger_msg,
                        WPARAM(0),
                        LPARAM(0),
                    )
                }
                .is_ok()
            {
                return LRESULT(1);
            }
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let focus_class = if gui.hwndFocus.is_invalid() {
            String::new()
        } else {
            window_class_name(gui.hwndFocus)
        };

        if !is_quicklook_file_list_focus(&fg_class, &focus_class, in_menu_mode) {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }
        if is_explorer_window_class(&fg_class)
            && !gui.hwndFocus.is_invalid()
            && has_disallowed_explorer_ancestor(fg_hwnd, gui.hwndFocus)
        {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(fg_hwnd, Some(&mut pid)) };
        if pid == 0 || target_raw == 0 || trigger_msg == 0 {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }
        let tab = if is_explorer_window_class(&fg_class) {
            focused_explorer_tab_hwnd(fg_hwnd, gui.hwndFocus)
                .or_else(|| active_explorer_tab_hwnd(fg_hwnd))
                .map_or(0, |h| h.0 as isize)
        } else {
            0
        };
        let owner = ProbeOwner {
            hwnd: fg_hwnd.0 as isize,
            pid,
            tab,
        };
        if PENDING.get().1 == Some(owner) {
            cancel_probe();
            INTERCEPTED_SPACE.arm(now_ms, is_packet);
            return LRESULT(1);
        }
        let generation = begin_probe(owner);
        if unsafe {
            PostMessageW(
                Some(HWND(target_raw as *mut core::ffi::c_void)),
                trigger_msg,
                WPARAM(generation),
                LPARAM(0),
            )
        }
        .is_ok()
        {
            INTERCEPTED_SPACE.arm(now_ms, is_packet);
            return LRESULT(1);
        }
        cancel_probe();

        unsafe { CallNextHookEx(hook, ncode, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_selection_cannot_reopen_after_cancellation_or_an_owner_change() {
        let owner = ProbeOwner {
            hwnd: 7,
            pid: 3,
            tab: 9,
        };
        for changed in [
            None,
            Some(ProbeOwner { hwnd: 8, ..owner }),
            Some(ProbeOwner { pid: 4, ..owner }),
            Some(ProbeOwner { tab: 10, ..owner }),
        ] {
            let request = begin_probe(owner);
            assert_eq!(finish_probe(request, changed), None);
            assert_eq!(probe_owner(request), None);
        }

        let closed = begin_probe(owner);
        cancel_probe();
        assert_eq!(finish_probe(closed, Some(owner)), None);
        let stale = begin_probe(owner);
        let latest = begin_probe(owner);
        assert_eq!(finish_probe(stale, Some(owner)), None);
        assert_eq!(finish_probe(latest, Some(owner)), Some(owner));
        assert_eq!(finish_probe(latest, Some(owner)), None);
    }

    #[test]
    fn class_helpers_recognize_explorer_and_desktop_classes() {
        assert!(is_explorer_window_class("CabinetWClass"));
        assert!(is_explorer_window_class("ExploreWClass"));
        assert!(!is_explorer_window_class("Progman"));
        assert!(!is_explorer_window_class("#32770"));

        assert!(is_desktop_shell_class("Progman"));
        assert!(is_desktop_shell_class("WorkerW"));
        assert!(!is_desktop_shell_class("CabinetWClass"));
        assert!(!is_desktop_shell_class("Shell_TrayWnd"));
    }

    #[test]
    fn quicklook_focus_classifier_accepts_only_file_list_whitelist() {
        for fg in ["CabinetWClass", "ExploreWClass", "Progman", "WorkerW"] {
            for focus in [
                "DirectUIHWND",
                "SysListView32",
                "SHELLDLL_DefView",
                "UIItemsView",
                "DUIViewWndClassName",
                "ShellTabWindowClass",
            ] {
                assert!(
                    is_quicklook_file_list_focus(fg, focus, false),
                    "expected ({fg}, {focus}) to trigger QuickLook"
                );
            }
        }
    }

    #[test]
    fn explorer_ancestor_filter_and_space_repeat_guard_behave_safely() {
        for blocked_ancestor in [
            "SearchEditBoxWrapperClass",
            "Address Band Root",
            "ReBarWindow32",
            "ProperTreeHost",
            "UniversalSearchBand",
            "WorkerW",
        ] {
            assert!(is_disallowed_explorer_ancestor_class(blocked_ancestor));
        }
        assert!(!is_disallowed_explorer_ancestor_class(
            "ShellTabWindowClass"
        ));
        assert!(!is_disallowed_explorer_ancestor_class("SHELLDLL_DefView"));
        assert!(!is_disallowed_explorer_ancestor_class("CabinetWClass"));

        let guard = SpaceInterceptGuard::new();
        // Repeated press inside hold window while key is down is suppressed.
        guard.arm(100, false);
        assert!(guard.should_suppress_repeat(250, true));
        // Auto-heals if WM_KEYUP was lost and key is no longer physically down.
        assert!(!guard.should_suppress_repeat(300, false));
        // Auto-heals if hold exceeds MAX_HOLD_MS.
        guard.arm(1000, false);
        assert!(!guard.should_suppress_repeat(2500, true));

        // VK_PACKET Space from RDP suppresses repeat even when GetAsyncKeyState is false,
        // clears cleanly on WM_KEYUP, and still self-heals on hold timeout.
        assert!(is_quicklook_space_key(0x20, 0));
        assert!(is_quicklook_space_key(0x20, 0x39));
        assert!(is_quicklook_space_key(0xE7, 0x20));
        assert!(is_quicklook_packet_space(0xE7, 0x20));
        assert!(!is_quicklook_space_key(0xE7, 0x41));
        assert!(!is_quicklook_space_key(0x41, 0x20));

        guard.arm(2000, true);
        assert!(guard.should_suppress_repeat(2100, false));
        guard.clear();
        assert!(!guard.should_suppress_repeat(2150, false));
        guard.arm(3000, true);
        assert!(!guard.should_suppress_repeat(4500, false));
    }

    #[test]
    fn quicklook_focus_classifier_rejects_rename_editors_dialogs_menus_and_win11_bridges() {
        for fg in ["CabinetWClass", "ExploreWClass", "Progman", "WorkerW"] {
            assert!(!is_quicklook_file_list_focus(fg, "DirectUIHWND", true));
            for rejected_focus in [
                "Edit",
                "RICHEDIT50W",
                "Microsoft.UI.Content.DesktopChildSiteBridge",
                "Windows.UI.Input.InputSite.WindowClass",
                "#32770",
                "ComboBox",
                "SysTreeView32",
                "ToolbarWindow32",
                "",
            ] {
                assert!(
                    !is_quicklook_file_list_focus(fg, rejected_focus, false),
                    "expected ({fg}, {rejected_focus}) to be rejected"
                );
            }
        }

        for rejected_fg in [
            "#32770",
            "Chrome_WidgetWin_1",
            "Notepad",
            "Shell_TrayWnd",
            "ApplicationFrameWindow",
            "",
        ] {
            assert!(
                !is_quicklook_file_list_focus(rejected_fg, "DirectUIHWND", false),
                "expected foreground class {rejected_fg} to be rejected"
            );
            assert!(
                !is_quicklook_file_list_focus(rejected_fg, "SysListView32", false),
                "expected foreground class {rejected_fg} to be rejected"
            );
        }
    }

    #[test]
    fn hook_lifecycle_and_non_windows_behavior_are_safe() {
        let mut hook = QuickLookHook::new();
        assert!(!hook.is_installed());
        hook.uninstall();
        assert!(!hook.is_installed());

        #[cfg(not(windows))]
        {
            assert!(hook.install(1, 0x8000).is_err());
            assert!(!hook.is_installed());
            assert!(resolve_quicklook_selected_path(0).is_none());
            assert!(resolve_quicklook_selected_path(1234).is_none());
            assert!(resolve_quicklook_selected_path_for_tab(0, 0).is_none());
            assert!(resolve_quicklook_selected_path_for_tab(1234, 5678).is_none());
            assert!(resolve_quicklook_selected_paths_for_tab(1234, 5678).is_empty());
            assert_eq!(is_quicklook_nav_key(0x26), Some(-1));
            assert_eq!(is_quicklook_nav_key(0x28), Some(1));
            assert_eq!(is_quicklook_nav_key(0x25), None);
            assert_eq!(is_quicklook_nav_key(0x27), None);
            set_quicklook_floating_preview_state(0, false);
            set_quicklook_floating_preview_state_with_owner(0, 0, false);
            set_quicklook_nav_message(0);
        }
    }
}
