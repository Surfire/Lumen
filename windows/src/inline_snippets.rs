//! Opt-in inline text snippet trigger monitoring and replacement for Windows.
//!
//! Safety & privacy invariants:
//! - Disabled by default; `WH_KEYBOARD_LL` is only installed when explicitly enabled.
//! - The rolling keystroke buffer lives exclusively in [`lumen_domain::snippets::SnippetTriggerMatcher`]
//!   in volatile process memory and is never persisted or logged.
//! - Self-injected `SendInput` keystrokes carry [`LUMEN_INLINE_SNIPPET_EXTRA`] in `dwExtraInfo`
//!   and are ignored immediately in the hook callback without mutating matcher state.
//! - Automatically pauses when focus is inside a password edit control (`ES_PASSWORD`), an IME
//!   composition session, Lumen's own window, an active shortcut recorder, or a user-excluded app.
//! - Remote desktop clients skip clipboard snapshot/restore to avoid corrupting redirected clipboards.

use lumen_domain::snippets::{
    DEFAULT_TRIGGER_IDLE_TIMEOUT_MS, KeystrokeEvent, SnippetTriggerMatcher, TriggerRule,
};

/// Magic tag placed in `KEYBDINPUT::dwExtraInfo` so our `WH_KEYBOARD_LL` callback ignores
/// synthetic Backspace / Ctrl+V / Left-Arrow events injected during snippet replacement.
pub const LUMEN_INLINE_SNIPPET_EXTRA: usize = 0x4C55_4D4E_0000_0053_u64 as usize;

/// Win32 `LLKHF_INJECTED` bit in `KBDLLHOOKSTRUCT::flags`.
pub const LLKHF_INJECTED_FLAG: u32 = 0x0000_0010;
/// Win32 `LLKHF_LOWER_IL_INJECTED` bit in `KBDLLHOOKSTRUCT::flags`.
pub const LLKHF_LOWER_IL_INJECTED_FLAG: u32 = 0x0000_0002;
/// Win32 Edit control password style (`ES_PASSWORD`).
pub const ES_PASSWORD_STYLE: u32 = 0x0020;

/// Default idle timeout after which the rolling keystroke buffer resets (5 seconds).
pub const DEFAULT_IDLE_TIMEOUT_MS: u64 = DEFAULT_TRIGGER_IDLE_TIMEOUT_MS;

/// Lowercase executable names of remote desktop clients where clipboard snapshot/restore
/// should be skipped to avoid interfering with remote clipboard redirection.
pub const REMOTE_DESKTOP_EXECUTABLES: &[&str] = &[
    "mstsc.exe",
    "msrdc.exe",
    "windowsapp.exe",
    "anydesk.exe",
    "teamviewer.exe",
    "parsec.exe",
    "parsecd.exe",
    "vmware-view.exe",
    "wfica32.exe",
    "rustdesk.exe",
];

/// Normalizes a user-configured excluded-application list into lowercase, trimmed, sorted,
/// deduplicated process names (e.g. `"1password.exe"`, `"keepass.exe"`).
pub fn normalize_excluded_apps(raw: &[String]) -> Vec<String> {
    let mut normalized: Vec<String> = raw
        .iter()
        .map(|entry| entry.trim().to_ascii_lowercase())
        .filter(|entry| !entry.is_empty())
        .collect();
    normalized.sort();
    normalized.dedup();
    normalized
}

/// Returns `true` when `process_name` matches an entry in `excluded_apps` (case-insensitive,
/// matching either the exact executable name or stem without `.exe`).
pub fn is_excluded_app(process_name: Option<&str>, excluded_apps: &[String]) -> bool {
    let Some(raw) = process_name else {
        return false;
    };
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    excluded_apps.iter().any(|entry| {
        let entry_lower = entry.trim().to_ascii_lowercase();
        let entry_stem = entry_lower.strip_suffix(".exe").unwrap_or(&entry_lower);
        !entry_lower.is_empty() && (lower == entry_lower || stem == entry_stem)
    })
}

/// Returns `true` when `process_name` is a known remote desktop client executable.
pub fn is_remote_desktop_process(process_name: Option<&str>) -> bool {
    let Some(raw) = process_name else {
        return false;
    };
    let lower = raw.trim().to_ascii_lowercase();
    REMOTE_DESKTOP_EXECUTABLES.contains(&lower.as_str())
}

/// Returns `true` when a Win32 control style includes `ES_PASSWORD`.
pub fn is_password_edit_style(window_style: u32) -> bool {
    (window_style & ES_PASSWORD_STYLE) != 0
}

/// Returns `true` when a `WH_KEYBOARD_LL` event should be ignored because it was injected
/// by Lumen itself or by another synthetic input source.
pub fn should_ignore_hook_event(flags: u32, extra_info: usize) -> bool {
    extra_info == LUMEN_INLINE_SNIPPET_EXTRA
        || (flags & (LLKHF_INJECTED_FLAG | LLKHF_LOWER_IL_INJECTED_FLAG)) != 0
}

/// Snapshot of foreground/focus security guards evaluated before feeding a keystroke to the matcher.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FocusGuardState {
    pub process_name: Option<String>,
    pub is_password_field: bool,
    pub is_ime_composing: bool,
    pub is_shortcut_recording: bool,
    pub is_lumen_foreground: bool,
}

/// Guard tracking the clipboard sequence number after Lumen writes temporary snippet text so
/// prior clipboard content is only restored if no external app modified the clipboard in between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardRestoreGuard {
    expected_seq: u32,
    prior_text: String,
}

impl ClipboardRestoreGuard {
    pub fn new(expected_seq: u32, prior_text: String) -> Self {
        Self {
            expected_seq,
            prior_text,
        }
    }

    /// Returns `true` if the clipboard sequence number is still unchanged since Lumen's write.
    pub fn should_restore(&self, current_seq: u32) -> bool {
        current_seq == self.expected_seq
    }

    pub fn prior_text(&self) -> &str {
        &self.prior_text
    }
}

/// A matched inline snippet trigger queued for main-thread replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingInlineTrigger {
    pub snippet_id: String,
    pub alias: String,
    pub delete_count: usize,
    pub skip_clipboard_restore: bool,
}

/// Pure, cross-platform state controller wrapping [`SnippetTriggerMatcher`] and all safety guards.
#[derive(Debug)]
pub struct InlineSnippetController {
    matcher: SnippetTriggerMatcher,
    enabled: bool,
    excluded_apps: Vec<String>,
    is_injecting: bool,
}

impl InlineSnippetController {
    pub fn new(idle_timeout_ms: u64) -> Self {
        Self {
            matcher: SnippetTriggerMatcher::new(idle_timeout_ms),
            enabled: false,
            excluded_apps: Vec::new(),
            is_injecting: false,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled != enabled {
            self.enabled = enabled;
            self.matcher.reset();
        }
    }

    pub fn excluded_apps(&self) -> &[String] {
        &self.excluded_apps
    }

    pub fn set_excluded_apps(&mut self, raw: &[String]) {
        self.excluded_apps = normalize_excluded_apps(raw);
        self.matcher.reset();
    }

    pub fn set_triggers(&mut self, rules: Vec<TriggerRule>) {
        self.matcher.set_triggers(rules);
    }

    pub fn set_injecting(&mut self, injecting: bool) {
        self.is_injecting = injecting;
        if injecting {
            self.matcher.reset();
        }
    }

    pub fn reset(&mut self) {
        self.matcher.reset();
    }

    /// Processes a single keystroke event through all safety guards and the shared Rust matcher.
    pub fn on_key_event(
        &mut self,
        event: KeystrokeEvent,
        now_ms: u64,
        flags: u32,
        extra_info: usize,
        focus: &FocusGuardState,
    ) -> Option<PendingInlineTrigger> {
        if !self.enabled || self.is_injecting {
            return None;
        }
        if should_ignore_hook_event(flags, extra_info) {
            return None;
        }
        if focus.is_lumen_foreground
            || focus.is_password_field
            || focus.is_ime_composing
            || focus.is_shortcut_recording
            || is_excluded_app(focus.process_name.as_deref(), &self.excluded_apps)
        {
            self.matcher.reset();
            return None;
        }

        let matched = self.matcher.push_key(event, now_ms)?;
        Some(PendingInlineTrigger {
            snippet_id: matched.snippet_id,
            alias: matched.alias,
            delete_count: matched.delete_count,
            skip_clipboard_restore: is_remote_desktop_process(focus.process_name.as_deref()),
        })
    }
}

#[cfg(windows)]
mod win32 {
    use super::*;
    use std::collections::VecDeque;
    use std::mem::size_of;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyboardLayout, GetKeyboardState, INPUT, INPUT_0, INPUT_KEYBOARD,
        KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput,
        ToUnicodeEx, VIRTUAL_KEY, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE,
        VK_HOME, VK_LCONTROL, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_NEXT, VK_PRIOR,
        VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB,
        VK_UP, VK_V,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GUITHREADINFO, GWL_STYLE, GetForegroundWindow, GetGUIThreadInfo,
        GetWindowLongW, GetWindowThreadProcessId, HHOOK, KBDLLHOOKSTRUCT, PostMessageW,
        SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };
    use windows::core::{PCWSTR, PWSTR};

    const GCS_COMPSTR: u32 = 0x0008;

    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmGetContext(hwnd: isize) -> isize;
        fn ImmReleaseContext(hwnd: isize, himc: isize) -> i32;
        fn ImmGetCompositionStringW(
            himc: isize,
            index: u32,
            lp_buf: *mut core::ffi::c_void,
            dw_buf_len: u32,
        ) -> i32;
    }

    static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TRIGGER_MSG: AtomicU32 = AtomicU32::new(0);
    static SHORTCUT_RECORDING: AtomicBool = AtomicBool::new(false);
    static HOOK_EPOCH: OnceLock<Instant> = OnceLock::new();
    static CONTROLLER: OnceLock<Mutex<InlineSnippetController>> = OnceLock::new();
    static PENDING_TRIGGERS: OnceLock<Mutex<VecDeque<PendingInlineTrigger>>> = OnceLock::new();

    fn controller() -> &'static Mutex<InlineSnippetController> {
        CONTROLLER.get_or_init(|| Mutex::new(InlineSnippetController::new(DEFAULT_IDLE_TIMEOUT_MS)))
    }

    fn pending_queue() -> &'static Mutex<VecDeque<PendingInlineTrigger>> {
        PENDING_TRIGGERS.get_or_init(|| Mutex::new(VecDeque::new()))
    }

    fn monotonic_ms() -> u64 {
        let epoch = HOOK_EPOCH.get_or_init(Instant::now);
        u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn current_hook() -> Option<HHOOK> {
        let raw = HOOK_HANDLE.load(Ordering::Acquire);
        (raw != 0).then_some(HHOOK(raw as *mut core::ffi::c_void))
    }

    fn foreground_process_name(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .is_ok();
        let _ = unsafe { windows::Win32::Foundation::CloseHandle(handle) };
        if !ok || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
    }

    fn is_ime_composing(hwnd: HWND) -> bool {
        if hwnd.0.is_null() {
            return false;
        }
        let himc = unsafe { ImmGetContext(hwnd.0 as isize) };
        if himc == 0 {
            return false;
        }
        let comp_bytes =
            unsafe { ImmGetCompositionStringW(himc, GCS_COMPSTR, core::ptr::null_mut(), 0) };
        let _ = unsafe { ImmReleaseContext(hwnd.0 as isize, himc) };
        comp_bytes > 0
    }

    fn capture_focus_guard_state() -> (FocusGuardState, u32) {
        let fg = unsafe { GetForegroundWindow() };
        if fg.0.is_null() {
            return (FocusGuardState::default(), 0);
        }
        let mut pid = 0u32;
        let tid = unsafe { GetWindowThreadProcessId(fg, Some(&mut pid)) };
        let is_lumen = pid == std::process::id();
        let process_name = if is_lumen {
            None
        } else {
            foreground_process_name(pid)
        };

        let mut focused_hwnd = fg;
        if tid != 0 {
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetGUIThreadInfo(tid, &mut gui) }.is_ok() && !gui.hwndFocus.0.is_null() {
                focused_hwnd = gui.hwndFocus;
            }
        }
        let style = unsafe { GetWindowLongW(focused_hwnd, GWL_STYLE) } as u32;
        let is_password = is_password_edit_style(style);
        let ime_active = is_ime_composing(focused_hwnd);

        (
            FocusGuardState {
                process_name,
                is_password_field: is_password,
                is_ime_composing: ime_active,
                is_shortcut_recording: SHORTCUT_RECORDING.load(Ordering::Acquire),
                is_lumen_foreground: is_lumen,
            },
            tid,
        )
    }

    fn translate_vk_to_char(vk: u32, scan_code: u32, tid: u32) -> Option<char> {
        let mut key_state = [0u8; 256];
        if unsafe { GetKeyboardState(&mut key_state) }.is_err() {
            return None;
        }
        // Populate async shift state so uppercase / symbol triggers work reliably inside WH_KEYBOARD_LL.
        if unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) } < 0 {
            key_state[usize::from(VK_SHIFT.0)] |= 0x80;
        }
        let layout = unsafe { GetKeyboardLayout(tid) };
        let mut out_buf = [0u16; 8];
        // Flag 0x04 preserves dead-key keyboard state without mutating the kernel layout table.
        let count =
            unsafe { ToUnicodeEx(vk, scan_code, &key_state, &mut out_buf, 0x04, Some(layout)) };
        if count == 1 {
            char::from_u32(u32::from(out_buf[0]))
        } else {
            None
        }
    }

    fn keystroke_event_from_ll(vk: u32, scan_code: u32, tid: u32) -> Option<KeystrokeEvent> {
        let ctrl_down = unsafe { GetAsyncKeyState(i32::from(VK_CONTROL.0)) } < 0;
        let alt_down = unsafe { GetAsyncKeyState(i32::from(VK_MENU.0)) } < 0;
        let win_down = unsafe {
            GetAsyncKeyState(i32::from(VK_LWIN.0)) < 0 || GetAsyncKeyState(i32::from(VK_RWIN.0)) < 0
        };
        // Ignore pure modifier keys without clearing the buffer.
        if matches!(
            VIRTUAL_KEY(vk as u16),
            VK_SHIFT
                | VK_LSHIFT
                | VK_RSHIFT
                | VK_CONTROL
                | VK_LCONTROL
                | VK_RCONTROL
                | VK_MENU
                | VK_LMENU
                | VK_RMENU
                | VK_LWIN
                | VK_RWIN
        ) {
            return None;
        }
        // Ctrl/Alt/Win shortcuts (except AltGr = Ctrl+Alt) reset the buffer.
        if win_down || (ctrl_down && !alt_down) || (alt_down && !ctrl_down) {
            return Some(KeystrokeEvent::Reset);
        }

        match VIRTUAL_KEY(vk as u16) {
            VK_BACK => Some(KeystrokeEvent::Backspace),
            VK_SPACE => Some(KeystrokeEvent::Char(' ')),
            VK_TAB => Some(KeystrokeEvent::Char('\t')),
            VK_RETURN => Some(KeystrokeEvent::Char('\n')),
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
            | VK_ESCAPE | VK_DELETE => Some(KeystrokeEvent::Reset),
            _ => translate_vk_to_char(vk, scan_code, tid).map(KeystrokeEvent::Char),
        }
    }

    unsafe extern "system" fn inline_snippet_hook_proc(
        n_code: i32,
        w_param: WPARAM,
        l_param: LPARAM,
    ) -> LRESULT {
        if n_code >= 0 {
            let msg = w_param.0 as u32;
            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                let info = unsafe { &*(l_param.0 as *const KBDLLHOOKSTRUCT) };
                if !should_ignore_hook_event(info.flags.0, info.dwExtraInfo) {
                    let (focus, tid) = capture_focus_guard_state();
                    let now_ms = monotonic_ms();
                    if let Some(event) = keystroke_event_from_ll(info.vkCode, info.scanCode, tid) {
                        let matched = {
                            let mut ctrl = match controller().lock() {
                                Ok(g) => g,
                                Err(p) => p.into_inner(),
                            };
                            ctrl.on_key_event(event, now_ms, info.flags.0, info.dwExtraInfo, &focus)
                        };
                        if let Some(trigger) = matched {
                            if let Ok(mut q) = pending_queue().lock() {
                                q.push_back(trigger);
                            }
                            let target = HOOK_TARGET_HWND.load(Ordering::Acquire);
                            let trigger_msg = HOOK_TRIGGER_MSG.load(Ordering::Acquire);
                            if target != 0 && trigger_msg != 0 {
                                let _ = unsafe {
                                    PostMessageW(
                                        Some(HWND(target as *mut core::ffi::c_void)),
                                        trigger_msg,
                                        WPARAM(0),
                                        LPARAM(0),
                                    )
                                };
                            }
                        }
                    }
                }
            }
        }
        unsafe { CallNextHookEx(current_hook(), n_code, w_param, l_param) }
    }

    fn tagged_key_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: LUMEN_INLINE_SNIPPET_EXTRA,
                },
            },
        }
    }

    /// Sends `count` synthetic Backspace keystrokes tagged with [`LUMEN_INLINE_SNIPPET_EXTRA`].
    pub fn send_backspaces_tagged(count: usize) -> bool {
        if count == 0 {
            return true;
        }
        let mut inputs = Vec::with_capacity(count * 2);
        for _ in 0..count {
            inputs.push(tagged_key_input(VK_BACK, KEYBD_EVENT_FLAGS(0)));
            inputs.push(tagged_key_input(VK_BACK, KEYEVENTF_KEYUP));
        }
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
    }

    /// Sends a synthetic `Ctrl+V` chord tagged with [`LUMEN_INLINE_SNIPPET_EXTRA`].
    pub fn send_ctrl_v_tagged() -> bool {
        let mut ups = Vec::new();
        for vk in [
            VK_LSHIFT, VK_RSHIFT, VK_SHIFT, VK_LMENU, VK_RMENU, VK_MENU, VK_LWIN, VK_RWIN,
        ] {
            if unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0 {
                ups.push(tagged_key_input(vk, KEYEVENTF_KEYUP));
            }
        }
        if !ups.is_empty() {
            let _ = unsafe { SendInput(&ups, size_of::<INPUT>() as i32) };
        }
        let inputs = [
            tagged_key_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
            tagged_key_input(VK_V, KEYBD_EVENT_FLAGS(0)),
            tagged_key_input(VK_V, KEYEVENTF_KEYUP),
            tagged_key_input(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
    }

    /// Sends `count` synthetic Left-Arrow keystrokes tagged with [`LUMEN_INLINE_SNIPPET_EXTRA`].
    pub fn send_left_arrows_tagged(count: usize) -> bool {
        if count == 0 {
            return true;
        }
        let mut inputs = Vec::with_capacity(count * 2);
        for _ in 0..count {
            inputs.push(tagged_key_input(VK_LEFT, KEYEVENTF_EXTENDEDKEY));
            inputs.push(tagged_key_input(
                VK_LEFT,
                KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
            ));
        }
        unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
    }

    /// Owned handle managing the opt-in Windows `WH_KEYBOARD_LL` inline snippet hook.
    #[derive(Debug, Default)]
    pub struct InlineSnippetHook {
        installed: bool,
    }

    impl InlineSnippetHook {
        pub fn new() -> Self {
            Self { installed: false }
        }

        /// Synchronizes hook installation state, trigger rules, and excluded applications.
        pub fn sync(
            &mut self,
            target_hwnd: isize,
            trigger_msg: u32,
            enabled: bool,
            excluded_apps: &[String],
            triggers: Vec<TriggerRule>,
        ) -> Result<(), String> {
            let has_triggers = !triggers.is_empty();
            {
                let mut ctrl = match controller().lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                ctrl.set_enabled(enabled);
                ctrl.set_excluded_apps(excluded_apps);
                ctrl.set_triggers(triggers);
            }

            let should_install = enabled && has_triggers && target_hwnd != 0 && trigger_msg != 0;
            if should_install && !self.installed {
                HOOK_TARGET_HWND.store(target_hwnd, Ordering::Release);
                HOOK_TRIGGER_MSG.store(trigger_msg, Ordering::Release);
                let hmod = unsafe { GetModuleHandleW(PCWSTR::null()) }
                    .ok()
                    .map(|m| HINSTANCE(m.0));
                let hhook = unsafe {
                    SetWindowsHookExW(WH_KEYBOARD_LL, Some(inline_snippet_hook_proc), hmod, 0)
                }
                .map_err(|err| format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {err}"))?;
                HOOK_HANDLE.store(hhook.0 as isize, Ordering::Release);
                self.installed = true;
            } else if !should_install && self.installed {
                self.uninstall();
            }
            Ok(())
        }

        pub fn set_shortcut_recording(recording: bool) {
            SHORTCUT_RECORDING.store(recording, Ordering::Release);
            Self::reset_buffer();
        }

        pub fn set_injecting(injecting: bool) {
            let mut ctrl = match controller().lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.set_injecting(injecting);
        }

        pub fn reset_buffer() {
            let mut ctrl = match controller().lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            ctrl.reset();
        }

        pub fn take_pending_trigger() -> Option<PendingInlineTrigger> {
            let mut q = match pending_queue().lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            q.pop_front()
        }

        pub fn uninstall(&mut self) {
            let prev = HOOK_HANDLE.swap(0, Ordering::AcqRel);
            if prev != 0 {
                let _ = unsafe { UnhookWindowsHookEx(HHOOK(prev as *mut core::ffi::c_void)) };
            }
            HOOK_TARGET_HWND.store(0, Ordering::Release);
            HOOK_TRIGGER_MSG.store(0, Ordering::Release);
            Self::reset_buffer();
            self.installed = false;
        }
    }

    impl Drop for InlineSnippetHook {
        fn drop(&mut self) {
            self.uninstall();
        }
    }
}

#[cfg(windows)]
pub use win32::{
    InlineSnippetHook, send_backspaces_tagged, send_ctrl_v_tagged, send_left_arrows_tagged,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn push_chars(
        ctrl: &mut InlineSnippetController,
        text: &str,
        focus: &FocusGuardState,
        start_ms: u64,
    ) -> Option<PendingInlineTrigger> {
        let mut last = None;
        for (idx, ch) in text.chars().enumerate() {
            last = ctrl.on_key_event(
                KeystrokeEvent::Char(ch),
                start_ms + (idx as u64) * 10,
                0,
                0,
                focus,
            );
        }
        last
    }

    #[test]
    fn controller_is_disabled_by_default_and_matches_when_enabled() {
        let mut ctrl = InlineSnippetController::new(DEFAULT_IDLE_TIMEOUT_MS);
        assert!(!ctrl.is_enabled());
        ctrl.set_triggers(vec![TriggerRule {
            id: "s1".to_string(),
            alias: ";sig".to_string(),
        }]);
        let normal = FocusGuardState {
            process_name: Some("notepad.exe".to_string()),
            ..FocusGuardState::default()
        };

        assert!(push_chars(&mut ctrl, ";sig ", &normal, 1000).is_none());

        ctrl.set_enabled(true);
        let matched = push_chars(&mut ctrl, ";sig ", &normal, 2000).expect("should match");
        assert_eq!(matched.snippet_id, "s1");
        assert_eq!(matched.alias, ";sig");
        assert_eq!(matched.delete_count, 5);
        assert!(!matched.skip_clipboard_restore);
    }

    #[test]
    fn self_injected_and_injected_flag_events_are_ignored() {
        assert!(should_ignore_hook_event(0, LUMEN_INLINE_SNIPPET_EXTRA));
        assert!(should_ignore_hook_event(LLKHF_INJECTED_FLAG, 0));
        assert!(should_ignore_hook_event(LLKHF_LOWER_IL_INJECTED_FLAG, 0));
        assert!(!should_ignore_hook_event(0, 0));

        let mut ctrl = InlineSnippetController::new(DEFAULT_IDLE_TIMEOUT_MS);
        ctrl.set_enabled(true);
        ctrl.set_triggers(vec![TriggerRule {
            id: "s1".to_string(),
            alias: ";hi".to_string(),
        }]);
        let normal = FocusGuardState {
            process_name: Some("notepad.exe".to_string()),
            ..FocusGuardState::default()
        };
        for ch in [';', 'h', 'i', ' '] {
            assert!(
                ctrl.on_key_event(
                    KeystrokeEvent::Char(ch),
                    1000,
                    0,
                    LUMEN_INLINE_SNIPPET_EXTRA,
                    &normal,
                )
                .is_none()
            );
        }
    }

    #[test]
    fn pause_guards_block_password_ime_recording_lumen_and_excluded_apps() {
        let mut ctrl = InlineSnippetController::new(DEFAULT_IDLE_TIMEOUT_MS);
        ctrl.set_enabled(true);
        ctrl.set_excluded_apps(&["1Password.exe".to_string(), "keepass".to_string()]);
        ctrl.set_triggers(vec![TriggerRule {
            id: "s1".to_string(),
            alias: ";hi".to_string(),
        }]);

        assert!(is_password_edit_style(ES_PASSWORD_STYLE));
        assert!(!is_password_edit_style(0));

        let cases = [
            FocusGuardState {
                process_name: Some("notepad.exe".to_string()),
                is_password_field: true,
                ..FocusGuardState::default()
            },
            FocusGuardState {
                process_name: Some("notepad.exe".to_string()),
                is_ime_composing: true,
                ..FocusGuardState::default()
            },
            FocusGuardState {
                process_name: Some("notepad.exe".to_string()),
                is_shortcut_recording: true,
                ..FocusGuardState::default()
            },
            FocusGuardState {
                process_name: Some("lumen.exe".to_string()),
                is_lumen_foreground: true,
                ..FocusGuardState::default()
            },
            FocusGuardState {
                process_name: Some("1password.exe".to_string()),
                ..FocusGuardState::default()
            },
            FocusGuardState {
                process_name: Some("KeePass.exe".to_string()),
                ..FocusGuardState::default()
            },
        ];

        for (i, focus) in cases.iter().enumerate() {
            assert!(
                push_chars(&mut ctrl, ";hi ", focus, 1000 + (i as u64) * 100).is_none(),
                "guard case {i} should pause inline expansion"
            );
        }
    }

    #[test]
    fn remote_desktop_process_sets_skip_clipboard_restore_and_guard_aborts_on_seq_change() {
        let mut ctrl = InlineSnippetController::new(DEFAULT_IDLE_TIMEOUT_MS);
        ctrl.set_enabled(true);
        ctrl.set_triggers(vec![TriggerRule {
            id: "s1".to_string(),
            alias: ";rdp".to_string(),
        }]);
        let rdp = FocusGuardState {
            process_name: Some("mstsc.exe".to_string()),
            ..FocusGuardState::default()
        };
        let matched = push_chars(&mut ctrl, ";rdp ", &rdp, 5000).expect("should match in mstsc");
        assert!(matched.skip_clipboard_restore);

        let guard = ClipboardRestoreGuard::new(42, "original clipboard".to_string());
        assert!(guard.should_restore(42));
        assert!(!guard.should_restore(43));
        assert_eq!(guard.prior_text(), "original clipboard");
    }
}
