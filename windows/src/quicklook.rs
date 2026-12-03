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

/// Resolves the currently selected file or folder path from the active Explorer or Desktop
/// window (`fg_hwnd`) without triggering cloud placeholder hydration.
pub fn resolve_quicklook_selected_path(fg_hwnd: isize) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        win32::resolve_quicklook_selected_path(fg_hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = fg_hwnd;
        None
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
struct SpaceInterceptGuard {
    active: std::sync::atomic::AtomicBool,
    pressed_ms: std::sync::atomic::AtomicU64,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl SpaceInterceptGuard {
    const MAX_HOLD_MS: u64 = 1500;

    const fn new() -> Self {
        Self {
            active: std::sync::atomic::AtomicBool::new(false),
            pressed_ms: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn clear(&self) {
        self.active
            .store(false, std::sync::atomic::Ordering::Release);
    }

    fn arm(&self, now_ms: u64) {
        self.pressed_ms
            .store(now_ms, std::sync::atomic::Ordering::Release);
        self.active
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn should_suppress_repeat(&self, now_ms: u64, key_still_down: bool) -> bool {
        if !self.active.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        let pressed_at = self.pressed_ms.load(std::sync::atomic::Ordering::Acquire);
        if now_ms.saturating_sub(pressed_at) >= Self::MAX_HOLD_MS || !key_still_down {
            self.active
                .store(false, std::sync::atomic::Ordering::Release);
            return false;
        }
        true
    }
}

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
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
    use std::time::Instant;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, FindWindowExW, GA_PARENT, GUI_INMENUMODE, GUI_POPUPMENUMODE,
        GUI_SYSTEMMENUMODE, GUITHREADINFO, GetAncestor, GetClassNameW, GetForegroundWindow,
        GetGUIThreadInfo, GetWindowThreadProcessId, HHOOK, IsWindowVisible, KBDLLHOOKSTRUCT,
        PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYUP,
    };
    use windows_core::{PCWSTR, w};

    static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TRIGGER_MSG: AtomicU32 = AtomicU32::new(0);
    static HOOK_EPOCH: OnceLock<Instant> = OnceLock::new();
    static INTERCEPTED_SPACE: SpaceInterceptGuard = SpaceInterceptGuard::new();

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
        if raw_hook != 0 {
            let _ = unsafe { UnhookWindowsHookEx(HHOOK(raw_hook as *mut core::ffi::c_void)) };
        }
        HOOK_HANDLE.store(0, Ordering::Release);
        HOOK_TARGET_HWND.store(0, Ordering::Release);
        HOOK_TRIGGER_MSG.store(0, Ordering::Release);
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

    pub(super) fn resolve_quicklook_selected_path(fg_hwnd: isize) -> Option<PathBuf> {
        if fg_hwnd == 0 {
            return None;
        }
        let hwnd = HWND(fg_hwnd as *mut core::ffi::c_void);
        let class = window_class_name(hwnd);
        if is_explorer_window_class(&class) {
            crate::selection::query_explorer_selected_paths(fg_hwnd)
                .into_iter()
                .next()
        } else if is_desktop_shell_class(&class) && has_shelldll_defview_child(hwnd) {
            crate::selection::query_desktop_selected_paths()
                .into_iter()
                .next()
        } else {
            None
        }
    }

    #[inline]
    fn any_modifier_down() -> bool {
        unsafe {
            GetAsyncKeyState(VK_CONTROL.0 as i32) < 0
                || GetAsyncKeyState(VK_MENU.0 as i32) < 0
                || GetAsyncKeyState(VK_SHIFT.0 as i32) < 0
                || GetAsyncKeyState(VK_LWIN.0 as i32) < 0
                || GetAsyncKeyState(VK_RWIN.0 as i32) < 0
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
            if kb.vkCode == VK_SPACE.0 as u32 {
                INTERCEPTED_SPACE.clear();
            }
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        if msg != WM_KEYDOWN || kb.vkCode != VK_SPACE.0 as u32 || any_modifier_down() {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let now_ms = monotonic_ms();
        let space_still_down = unsafe { GetAsyncKeyState(VK_SPACE.0 as i32) < 0 };
        if INTERCEPTED_SPACE.should_suppress_repeat(now_ms, space_still_down) {
            return LRESULT(1);
        }

        let fg_hwnd = unsafe { GetForegroundWindow() };
        if fg_hwnd.is_invalid() {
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
        if !gui.hwndCaret.is_invalid() {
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

        let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
        let trigger_msg = HOOK_TRIGGER_MSG.load(Ordering::Acquire);
        if target_raw != 0
            && trigger_msg != 0
            && unsafe {
                PostMessageW(
                    Some(HWND(target_raw as *mut core::ffi::c_void)),
                    trigger_msg,
                    WPARAM(fg_hwnd.0 as usize),
                    LPARAM(0),
                )
            }
            .is_ok()
        {
            INTERCEPTED_SPACE.arm(now_ms);
            return LRESULT(1);
        }

        unsafe { CallNextHookEx(hook, ncode, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        guard.arm(100);
        assert!(guard.should_suppress_repeat(250, true));
        // Auto-heals if WM_KEYUP was lost and key is no longer physically down.
        assert!(!guard.should_suppress_repeat(300, false));
        // Auto-heals if hold exceeds MAX_HOLD_MS.
        guard.arm(1000);
        assert!(!guard.should_suppress_repeat(2500, true));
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
        }
    }
}
