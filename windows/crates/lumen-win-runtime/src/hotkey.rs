//! Global Win32 hotkey registration and conflict diagnostics.

use crate::protocol::HotKeyStatusView;
use lumen_domain::double_tap::{
    DoubleTapAction, DoubleTapEventKind, DoubleTapModifier, DoubleTapState,
};
use serde::{Deserialize, Serialize};

pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

/// Win32 virtual-key codes for modifier keys used by the double-tap hook.
pub const VK_SHIFT: u32 = 0x10;
pub const VK_CONTROL: u32 = 0x11;
pub const VK_MENU: u32 = 0x12;
/// Win32 virtual-key code for the Left Windows key.
pub const VK_LWIN: u32 = 0x5B;
/// Win32 virtual-key code for the Right Windows key.
pub const VK_RWIN: u32 = 0x5C;
pub const VK_LSHIFT: u32 = 0xA0;
pub const VK_RSHIFT: u32 = 0xA1;
pub const VK_LCONTROL: u32 = 0xA2;
pub const VK_RCONTROL: u32 = 0xA3;
pub const VK_LMENU: u32 = 0xA4;
pub const VK_RMENU: u32 = 0xA5;
/// Distinct Win32 `RegisterHotKey` ID for the standalone global Clipboard History shortcut.
pub const CLIPBOARD_HOTKEY_ID: i32 = 2;
/// Base Win32 `RegisterHotKey` ID (`0x4C70..=0x4C75`) for the 6 optional global window tiling shortcuts (`#166`).
pub const TILING_HOTKEY_BASE_ID: i32 = 0x4C70;

/// Maps a [`lumen_domain::window_layout::TilingHotkeyAction`] to its dedicated Win32 `RegisterHotKey` ID (`0x4C70..=0x4C75`).
pub const fn tiling_hotkey_id(action: lumen_domain::window_layout::TilingHotkeyAction) -> i32 {
    use lumen_domain::window_layout::TilingHotkeyAction as A;
    match action {
        A::LeftHalf => TILING_HOTKEY_BASE_ID,
        A::RightHalf => TILING_HOTKEY_BASE_ID + 1,
        A::Maximize => TILING_HOTKEY_BASE_ID + 2,
        A::Center => TILING_HOTKEY_BASE_ID + 3,
        A::Swap => TILING_HOTKEY_BASE_ID + 4,
        A::Rotate => TILING_HOTKEY_BASE_ID + 5,
    }
}

/// Maps a Win32 `WM_HOTKEY` identifier in `0x4C70..=0x4C75` back to its [`lumen_domain::window_layout::TilingHotkeyAction`].
pub const fn tiling_action_from_hotkey_id(
    id: i32,
) -> Option<lumen_domain::window_layout::TilingHotkeyAction> {
    use lumen_domain::window_layout::TilingHotkeyAction as A;
    match id {
        0x4C70 => Some(A::LeftHalf),
        0x4C71 => Some(A::RightHalf),
        0x4C72 => Some(A::Maximize),
        0x4C73 => Some(A::Center),
        0x4C74 => Some(A::Swap),
        0x4C75 => Some(A::Rotate),
        _ => None,
    }
}

/// Parses a snake_case or kebab-case tiling hotkey action slug (`"left_half"`, `"swap"`, `"rotate"`, etc.).
pub fn parse_tiling_hotkey_action(
    raw: &str,
) -> Option<lumen_domain::window_layout::TilingHotkeyAction> {
    use lumen_domain::window_layout::TilingHotkeyAction as A;
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "left_half" => Some(A::LeftHalf),
        "right_half" => Some(A::RightHalf),
        "maximize" => Some(A::Maximize),
        "center" => Some(A::Center),
        "swap" => Some(A::Swap),
        "rotate" => Some(A::Rotate),
        _ => None,
    }
}
/// Maximum duration (ms) for a bare Windows key press-and-release to count as a tap.
pub const MAX_WIN_TAP_HOLD_MS: u64 = 800;

/// Global shortcut configuration (Win32 modifier mask + virtual-key code, or double-tap modifier).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotKeyConfig {
    #[serde(default)]
    pub modifiers: u32,
    #[serde(default)]
    pub vk: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_tap: Option<DoubleTapModifier>,
}

impl Default for HotKeyConfig {
    fn default() -> Self {
        // Alt + Space (MOD_ALT = 0x0001, VK_SPACE = 0x20)
        Self {
            modifiers: MOD_ALT,
            vk: 0x20,
            double_tap: None,
        }
    }
}

impl HotKeyConfig {
    /// Constructs a standard modifier + virtual-key shortcut (or standalone Win key).
    pub const fn new(modifiers: u32, vk: u32) -> Self {
        Self {
            modifiers,
            vk,
            double_tap: None,
        }
    }

    /// Constructs a double-tap modifier global hotkey (`Double+Ctrl`, `Double+Alt`,
    /// `Double+Shift`, or `Double+Win`).
    pub const fn from_double_tap(modifier: DoubleTapModifier) -> Self {
        Self {
            modifiers: 0,
            vk: 0,
            double_tap: Some(modifier),
        }
    }

    /// Returns `true` when this shortcut is a double-tap modifier trigger.
    pub const fn is_double_tap(&self) -> bool {
        self.double_tap.is_some()
    }

    /// Returns `true` when this shortcut is a standalone bare Windows key (`Win` / `RWin`),
    /// which requires a low-level `WH_KEYBOARD_LL` tap hook rather than Win32 `RegisterHotKey`.
    pub fn is_standalone_win_key(&self) -> bool {
        self.double_tap.is_none()
            && (self.modifiers & 0x000F) == 0
            && matches!(self.vk, VK_LWIN | VK_RWIN)
    }

    /// Returns `true` when this shortcut is valid for global registration on Windows.
    pub fn is_valid(&self) -> bool {
        let clean_mods = self.modifiers & 0x000F;
        if self.double_tap.is_some() {
            return clean_mods == 0 && self.vk == 0;
        }
        if self.vk == 0 || self.vk > 0xFE {
            return false;
        }
        if matches!(self.vk, VK_LWIN | VK_RWIN) {
            return clean_mods == 0;
        }
        let is_function_key = (0x70..=0x87).contains(&self.vk);
        clean_mods != 0 || is_function_key
    }

    /// Parses a human-readable shortcut specification such as `"Alt+Space"`,
    /// `"Ctrl+Shift+Space"`, `"Win+Space"`, standalone `"Win"` / `"RWin"`,
    /// or double-tap `"Double+Ctrl"` / `"Double+Alt"` / `"Double+Shift"` / `"Double+Win"`
    /// into a `HotKeyConfig`.
    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }

        if let Some(modifier) = DoubleTapModifier::parse_canonical(trimmed) {
            return Some(Self::from_double_tap(modifier));
        }

        // Single standalone Windows key (`Win`, `LWin`, `RWin`, `Right Win`, etc.).
        if !trimmed.contains('+') {
            match trimmed.to_ascii_lowercase().as_str() {
                "win" | "lwin" | "leftwin" | "left win" | "left_win" | "super" | "meta" | "cmd"
                | "command" => {
                    return Some(Self::new(0, VK_LWIN));
                }
                "rwin" | "rightwin" | "right win" | "right_win" => {
                    return Some(Self::new(0, VK_RWIN));
                }
                _ => {}
            }
        }

        let mut modifiers = 0u32;
        let mut vk: Option<u32> = None;

        for raw_part in trimmed.split('+') {
            let token = raw_part.trim();
            if token.is_empty() {
                return None;
            }
            let lower = token.to_ascii_lowercase();
            match lower.as_str() {
                "alt" | "option" => modifiers |= MOD_ALT,
                "ctrl" | "control" => modifiers |= MOD_CONTROL,
                "shift" => modifiers |= MOD_SHIFT,
                "win" | "super" | "meta" | "cmd" | "command" => modifiers |= MOD_WIN,
                _ => {
                    if vk.is_some() {
                        return None;
                    }
                    vk = Some(parse_vk_token(&lower)?);
                }
            }
        }

        let key = vk?;
        let candidate = Self::new(modifiers, key);
        candidate.is_valid().then_some(candidate)
    }

    /// Formats the modifier mask and virtual key (or double-tap modifier) into a human-readable label.
    pub fn format_shortcut(&self) -> String {
        if let Some(modifier) = self.double_tap {
            return modifier.canonical_windows().to_string();
        }
        if self.is_standalone_win_key() {
            return match self.vk {
                VK_RWIN => "RWin".to_string(),
                _ => "Win".to_string(),
            };
        }
        let mut parts = Vec::new();
        if self.modifiers & MOD_CONTROL != 0 {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers & MOD_ALT != 0 {
            parts.push("Alt".to_string());
        }
        if self.modifiers & MOD_SHIFT != 0 {
            parts.push("Shift".to_string());
        }
        if self.modifiers & MOD_WIN != 0 {
            parts.push("Win".to_string());
        }
        let key = match self.vk {
            0x20 => "Space".to_string(),
            0x0D => "Enter".to_string(),
            0x09 => "Tab".to_string(),
            0x1B => "Esc".to_string(),
            0x08 => "Backspace".to_string(),
            0x2E => "Delete".to_string(),
            0xBC => ",".to_string(),
            0xBE => ".".to_string(),
            0xBF => "/".to_string(),
            0xBD => "-".to_string(),
            0xBB => "=".to_string(),
            0xC0 => "`".to_string(),
            0xDB => "[".to_string(),
            0xDD => "]".to_string(),
            0xBA => ";".to_string(),
            0xDE => "'".to_string(),
            0xDC => "\\".to_string(),
            VK_LWIN => "Win".to_string(),
            VK_RWIN => "RWin".to_string(),
            0x70..=0x87 => format!("F{}", self.vk - 0x70 + 1),
            0x41..=0x5A | 0x30..=0x39 => (self.vk as u8 as char).to_string(),
            other => format!("VK_{other:#X}"),
        };
        parts.push(key);
        parts.join("+")
    }
}

fn parse_vk_token(lower: &str) -> Option<u32> {
    match lower {
        "space" | "spacebar" => Some(0x20),
        "enter" | "return" => Some(0x0D),
        "tab" => Some(0x09),
        "esc" | "escape" => Some(0x1B),
        "backspace" => Some(0x08),
        "delete" | "del" => Some(0x2E),
        "," | "comma" => Some(0xBC),
        "." | "period" => Some(0xBE),
        "/" | "slash" => Some(0xBF),
        "-" | "minus" => Some(0xBD),
        "=" | "equal" => Some(0xBB),
        "`" | "backquote" | "grave" => Some(0xC0),
        "[" | "bracketleft" => Some(0xDB),
        "]" | "bracketright" => Some(0xDD),
        ";" | "semicolon" => Some(0xBA),
        "'" | "quote" => Some(0xDE),
        "\\" | "backslash" => Some(0xDC),
        _ => {
            if let Some(num) = lower.strip_prefix('f')
                && let Ok(idx) = num.parse::<u32>()
                && (1..=24).contains(&idx)
            {
                return Some(0x70 + idx - 1);
            }
            if let Some(rest) = lower.strip_prefix("vk_") {
                let parsed = if let Some(hex) = rest.strip_prefix("0x") {
                    u32::from_str_radix(hex, 16).ok()
                } else {
                    rest.parse::<u32>().ok()
                };
                return parsed.filter(|&code| (1..=0xFE).contains(&code));
            }
            let bytes = lower.as_bytes();
            if bytes.len() == 1 && bytes[0].is_ascii_alphanumeric() {
                return Some(bytes[0].to_ascii_uppercase() as u32);
            }
            None
        }
    }
}

/// Live registration status for the global launcher hotkey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotKeyStatus {
    pub active: bool,
    pub shortcut: String,
    pub conflict: Option<String>,
}

impl Default for HotKeyStatus {
    fn default() -> Self {
        Self {
            active: false,
            shortcut: HotKeyConfig::default().format_shortcut(),
            conflict: None,
        }
    }
}

impl From<&HotKeyStatus> for HotKeyStatusView {
    fn from(status: &HotKeyStatus) -> Self {
        Self {
            active: status.active,
            shortcut: status.shortcut.clone(),
            conflict: status.conflict.clone(),
        }
    }
}

/// Target key selector for [`WinTapStateMachine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinTapTarget {
    /// Matches one specific Windows key (`VK_LWIN` or `VK_RWIN`) for global wake.
    Single(u32),
    /// Matches either `VK_LWIN` or `VK_RWIN` during Settings shortcut recording.
    AnyWin,
}

impl WinTapTarget {
    pub fn matches(self, vk: u32) -> bool {
        match self {
            Self::Single(expected) => vk == expected,
            Self::AnyWin => matches!(vk, VK_LWIN | VK_RWIN),
        }
    }
}

/// Decision returned by [`WinTapStateMachine::on_key_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinTapAction {
    /// Pass the hardware key event straight through to Windows unchanged.
    PassThrough,
    /// Clean standalone Windows key tap completed: suppress Start Menu with an unassigned mask key
    /// and notify Lumen with the triggered virtual-key code (`VK_LWIN` or `VK_RWIN`).
    TriggerAndMaskStartMenu(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WinTapPhase {
    Idle,
    Armed { vk: u32, pressed_at_ms: u64 },
    DisarmedWhileHeld { vk: u32 },
}

/// Pure, cross-platform testable state machine distinguishing a clean single-tap of the Windows
/// key from any composite `Win+<key>` / `Ctrl+Win+<key>` / `Win+Click` chord or aborted long hold.
#[derive(Clone, Copy, Debug)]
pub struct WinTapStateMachine {
    target: WinTapTarget,
    phase: WinTapPhase,
}

impl WinTapStateMachine {
    pub const fn new(target: WinTapTarget) -> Self {
        Self {
            target,
            phase: WinTapPhase::Idle,
        }
    }

    pub fn reset(&mut self) {
        self.phase = WinTapPhase::Idle;
    }

    pub fn on_key_event(
        &mut self,
        is_down: bool,
        vk: u32,
        now_ms: u64,
        other_modifier_or_mouse_down: bool,
    ) -> WinTapAction {
        if is_down {
            match self.phase {
                WinTapPhase::Idle => {
                    if self.target.matches(vk) {
                        self.phase = if other_modifier_or_mouse_down {
                            WinTapPhase::DisarmedWhileHeld { vk }
                        } else {
                            WinTapPhase::Armed {
                                vk,
                                pressed_at_ms: now_ms,
                            }
                        };
                    }
                }
                WinTapPhase::Armed { vk: armed_vk, .. } => {
                    if vk != armed_vk {
                        self.phase = WinTapPhase::DisarmedWhileHeld { vk: armed_vk };
                    }
                }
                WinTapPhase::DisarmedWhileHeld { .. } => {}
            }
            return WinTapAction::PassThrough;
        }

        match self.phase {
            WinTapPhase::Idle => WinTapAction::PassThrough,
            WinTapPhase::Armed {
                vk: armed_vk,
                pressed_at_ms,
            } => {
                if vk == armed_vk {
                    self.phase = WinTapPhase::Idle;
                    if !other_modifier_or_mouse_down
                        && now_ms.saturating_sub(pressed_at_ms) <= MAX_WIN_TAP_HOLD_MS
                    {
                        return WinTapAction::TriggerAndMaskStartMenu(armed_vk);
                    }
                } else {
                    self.phase = WinTapPhase::DisarmedWhileHeld { vk: armed_vk };
                }
                WinTapAction::PassThrough
            }
            WinTapPhase::DisarmedWhileHeld { vk: held_vk } => {
                if vk == held_vk {
                    self.phase = WinTapPhase::Idle;
                }
                WinTapAction::PassThrough
            }
        }
    }
}

/// Maps a Win32 virtual-key code to its corresponding [`DoubleTapModifier`], if any.
pub const fn vk_to_double_tap_modifier(vk: u32) -> Option<DoubleTapModifier> {
    match vk {
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => Some(DoubleTapModifier::Control),
        VK_MENU | VK_LMENU | VK_RMENU => Some(DoubleTapModifier::Alt),
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => Some(DoubleTapModifier::Shift),
        VK_LWIN | VK_RWIN => Some(DoubleTapModifier::Super),
        _ => None,
    }
}

/// Action returned by [`TapHookMachine::on_key_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TapHookAction {
    /// Pass the hardware key event straight through to Windows unchanged.
    PassThrough,
    /// Clean standalone Windows key tap completed: suppress Start Menu with an unassigned mask key
    /// and notify Lumen with the triggered virtual-key code (`VK_LWIN` or `VK_RWIN`).
    TriggerAndMaskStartMenu(u32),
    /// Clean double-tap modifier gesture completed: notify Lumen and ALWAYS pass hardware keys
    /// through via `CallNextHookEx` (zero stuck-key risk).
    TriggerDoubleTap {
        modifier: DoubleTapModifier,
        vk: u32,
    },
}

/// Unified pure, cross-platform testable state machine powering the optional `WH_KEYBOARD_LL`
/// hook for EITHER standalone `Win` / `RWin` tap OR double-tap modifier hotkeys.
#[derive(Clone, Copy, Debug)]
pub enum TapHookMachine {
    WinTap(WinTapStateMachine),
    DoubleTap(DoubleTapState),
}

impl TapHookMachine {
    pub const fn win_tap(target: WinTapTarget) -> Self {
        Self::WinTap(WinTapStateMachine::new(target))
    }

    pub const fn double_tap(modifier: DoubleTapModifier) -> Self {
        Self::DoubleTap(DoubleTapState::new(modifier))
    }

    pub fn reset(&mut self) {
        match self {
            Self::WinTap(sm) => sm.reset(),
            Self::DoubleTap(st) => st.reset(),
        }
    }

    pub fn on_key_event(
        &mut self,
        is_down: bool,
        vk: u32,
        now_ms: u64,
        other_modifier_or_mouse_down: bool,
    ) -> TapHookAction {
        match self {
            Self::WinTap(sm) => {
                match sm.on_key_event(is_down, vk, now_ms, other_modifier_or_mouse_down) {
                    WinTapAction::PassThrough => TapHookAction::PassThrough,
                    WinTapAction::TriggerAndMaskStartMenu(triggered_vk) => {
                        TapHookAction::TriggerAndMaskStartMenu(triggered_vk)
                    }
                }
            }
            Self::DoubleTap(state) => {
                let Some(target) = state.target_modifier() else {
                    return TapHookAction::PassThrough;
                };
                if vk_to_double_tap_modifier(vk) == Some(target) {
                    let event = if is_down {
                        DoubleTapEventKind::TargetDown
                    } else {
                        DoubleTapEventKind::TargetUp
                    };
                    if state.step(event, now_ms, other_modifier_or_mouse_down)
                        == DoubleTapAction::Trigger
                    {
                        return TapHookAction::TriggerDoubleTap {
                            modifier: target,
                            vk,
                        };
                    }
                } else if is_down {
                    // Any non-target key down (letters like C/V, Space, or another modifier)
                    // interrupts the gesture so Ctrl+C -> Ctrl+V never falsely triggers.
                    let _ = state.step(
                        DoubleTapEventKind::Interrupt,
                        now_ms,
                        other_modifier_or_mouse_down,
                    );
                }
                TapHookAction::PassThrough
            }
        }
    }
}

#[cfg(windows)]
mod win_tap_hook {
    use super::*;
    use std::mem::size_of;
    use std::sync::{
        Mutex, OnceLock,
        atomic::{AtomicIsize, AtomicU8, AtomicU32, Ordering},
    };
    use std::time::Instant;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
        VK_CONTROL as WIN32_VK_CONTROL, VK_LBUTTON, VK_LWIN as WIN32_VK_LWIN, VK_MBUTTON,
        VK_MENU as WIN32_VK_MENU, VK_RBUTTON, VK_RWIN as WIN32_VK_RWIN, VK_SHIFT as WIN32_VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED,
        PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYDOWN, WM_SYSKEYUP,
    };
    use windows_core::PCWSTR;

    /// Magic tag placed in `KEYBDINPUT::dwExtraInfo` so our own `WH_KEYBOARD_LL` callback
    /// ignores the synthetic Start Menu mask sequence without touching any lock.
    const LUMEN_WIN_MASK_EXTRA: usize = 0x4C55_4D4E_0000_00E8_u64 as usize;
    /// Unassigned Win32 virtual-key code used to mask Windows Explorer's lone-Win Start Menu trigger.
    const VK_START_MENU_MASK: u16 = 0xE8;
    const HOOK_MODE_WIN_TAP: u8 = 0;

    static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
    static HOOK_TRIGGER_MSG: AtomicU32 = AtomicU32::new(0);
    /// `0` for standalone Win tap / recorder, or `DoubleTapModifier::as_u8()` (`1..=4`).
    static HOOK_MODE: AtomicU8 = AtomicU8::new(HOOK_MODE_WIN_TAP);
    static HOOK_EPOCH: OnceLock<Instant> = OnceLock::new();
    static TAP_MACHINE: OnceLock<Mutex<TapHookMachine>> = OnceLock::new();

    fn tap_machine() -> &'static Mutex<TapHookMachine> {
        TAP_MACHINE.get_or_init(|| Mutex::new(TapHookMachine::win_tap(WinTapTarget::AnyWin)))
    }

    fn monotonic_ms() -> u64 {
        let epoch = HOOK_EPOCH.get_or_init(Instant::now);
        u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn current_hook() -> Option<HHOOK> {
        let raw = HOOK_HANDLE.load(Ordering::Acquire);
        (raw != 0).then_some(HHOOK(raw as *mut core::ffi::c_void))
    }

    fn other_modifier_or_mouse_down(win_vk: u32) -> bool {
        let other_win = if win_vk == VK_LWIN {
            WIN32_VK_RWIN
        } else {
            WIN32_VK_LWIN
        };
        unsafe {
            GetAsyncKeyState(WIN32_VK_CONTROL.0 as i32) < 0
                || GetAsyncKeyState(WIN32_VK_MENU.0 as i32) < 0
                || GetAsyncKeyState(WIN32_VK_SHIFT.0 as i32) < 0
                || GetAsyncKeyState(other_win.0 as i32) < 0
                || GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
                || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
                || GetAsyncKeyState(VK_MBUTTON.0 as i32) < 0
        }
    }

    fn other_modifier_or_mouse_down_for_double_tap(target: DoubleTapModifier) -> bool {
        unsafe {
            let ctrl = target != DoubleTapModifier::Control
                && GetAsyncKeyState(WIN32_VK_CONTROL.0 as i32) < 0;
            let alt =
                target != DoubleTapModifier::Alt && GetAsyncKeyState(WIN32_VK_MENU.0 as i32) < 0;
            let shift =
                target != DoubleTapModifier::Shift && GetAsyncKeyState(WIN32_VK_SHIFT.0 as i32) < 0;
            let win = target != DoubleTapModifier::Super
                && (GetAsyncKeyState(WIN32_VK_LWIN.0 as i32) < 0
                    || GetAsyncKeyState(WIN32_VK_RWIN.0 as i32) < 0);
            let mouse = GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0
                || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
                || GetAsyncKeyState(VK_MBUTTON.0 as i32) < 0;
            ctrl || alt || shift || win || mouse
        }
    }

    fn send_start_menu_mask_and_win_up(vk: u32) -> bool {
        let mask_vk = VIRTUAL_KEY(VK_START_MENU_MASK);
        let win_vk = VIRTUAL_KEY(vk as u16);
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: mask_vk,
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: LUMEN_WIN_MASK_EXTRA,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: mask_vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: LUMEN_WIN_MASK_EXTRA,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: win_vk,
                        wScan: 0,
                        dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: LUMEN_WIN_MASK_EXTRA,
                    },
                },
            },
        ];
        let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
        sent == inputs.len() as u32
    }

    fn install_machine(
        target_hwnd: isize,
        trigger_msg: u32,
        machine: TapHookMachine,
    ) -> Result<isize, String> {
        if target_hwnd == 0 || trigger_msg == 0 {
            return Err("invalid target window or message for keyboard hook".to_string());
        }
        // Tear down any lingering previous hook handle before replacing globals.
        let prev = HOOK_HANDLE.swap(0, Ordering::AcqRel);
        if prev != 0 {
            let _ = unsafe { UnhookWindowsHookEx(HHOOK(prev as *mut core::ffi::c_void)) };
        }
        let mode = match machine {
            TapHookMachine::WinTap(_) => HOOK_MODE_WIN_TAP,
            TapHookMachine::DoubleTap(st) => st.target,
        };
        {
            let mut guard = match tap_machine().lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            *guard = machine;
        }
        HOOK_MODE.store(mode, Ordering::Release);
        HOOK_TARGET_HWND.store(target_hwnd, Ordering::Release);
        HOOK_TRIGGER_MSG.store(trigger_msg, Ordering::Release);

        let hmod = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .ok()
            .map(|m| HINSTANCE(m.0));
        let hhook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(win_tap_hook_proc), hmod, 0) }
            .map_err(|err| format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {err}"))?;
        let raw = hhook.0 as isize;
        HOOK_HANDLE.store(raw, Ordering::Release);
        Ok(raw)
    }

    pub(super) fn install(
        target_hwnd: isize,
        trigger_msg: u32,
        target: WinTapTarget,
    ) -> Result<isize, String> {
        install_machine(target_hwnd, trigger_msg, TapHookMachine::win_tap(target))
    }

    pub(super) fn install_double_tap(
        target_hwnd: isize,
        trigger_msg: u32,
        modifier: DoubleTapModifier,
    ) -> Result<isize, String> {
        install_machine(
            target_hwnd,
            trigger_msg,
            TapHookMachine::double_tap(modifier),
        )
    }

    pub(super) fn uninstall(raw_hook: isize) {
        if raw_hook != 0 {
            let _ = HOOK_HANDLE.compare_exchange(raw_hook, 0, Ordering::AcqRel, Ordering::Acquire);
            let _ = unsafe { UnhookWindowsHookEx(HHOOK(raw_hook as *mut core::ffi::c_void)) };
        }
        if HOOK_HANDLE.load(Ordering::Acquire) == 0 {
            HOOK_MODE.store(HOOK_MODE_WIN_TAP, Ordering::Release);
            HOOK_TARGET_HWND.store(0, Ordering::Release);
            HOOK_TRIGGER_MSG.store(0, Ordering::Release);
            let mut guard = match tap_machine().lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.reset();
        }
    }

    unsafe extern "system" fn win_tap_hook_proc(
        ncode: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let hook = current_hook();
        if ncode < 0 || lparam.0 == 0 {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        // Ignore our own Start Menu mask sequence and all injected synthetic events before locking.
        if kb.dwExtraInfo == LUMEN_WIN_MASK_EXTRA
            || kb.flags.contains(LLKHF_INJECTED)
            || kb.flags.contains(LLKHF_LOWER_IL_INJECTED)
        {
            return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) };
        }

        let msg = wparam.0 as u32;
        let is_down = match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN => true,
            WM_KEYUP | WM_SYSKEYUP => false,
            _ => return unsafe { CallNextHookEx(hook, ncode, wparam, lparam) },
        };

        let now_ms = monotonic_ms();
        let mode = HOOK_MODE.load(Ordering::Acquire);
        let other_down = if mode == HOOK_MODE_WIN_TAP {
            if matches!(kb.vkCode, VK_LWIN | VK_RWIN) {
                other_modifier_or_mouse_down(kb.vkCode)
            } else {
                false
            }
        } else if let Some(target) = DoubleTapModifier::from_u8(mode) {
            if vk_to_double_tap_modifier(kb.vkCode) == Some(target) {
                other_modifier_or_mouse_down_for_double_tap(target)
            } else {
                false
            }
        } else {
            false
        };

        // Release the mutex before SendInput / PostMessageW / CallNextHookEx to avoid re-entrancy deadlocks.
        let action = {
            let mut guard = match tap_machine().lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.on_key_event(is_down, kb.vkCode, now_ms, other_down)
        };

        match action {
            TapHookAction::PassThrough => {}
            TapHookAction::TriggerAndMaskStartMenu(triggered_vk) => {
                // Atomically inject unassigned mask key 0xE8 + synthetic Win UP before swallowing the
                // original Win UP. If UIPI blocks SendInput over an elevated window, fall through so
                // the Windows key never gets stuck down.
                if send_start_menu_mask_and_win_up(triggered_vk) {
                    let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
                    let trigger_msg = HOOK_TRIGGER_MSG.load(Ordering::Acquire);
                    if target_raw != 0 && trigger_msg != 0 {
                        let _ = unsafe {
                            PostMessageW(
                                Some(HWND(target_raw as *mut core::ffi::c_void)),
                                trigger_msg,
                                WPARAM(triggered_vk as usize),
                                LPARAM(0),
                            )
                        };
                    }
                    return LRESULT(1);
                }
            }
            TapHookAction::TriggerDoubleTap { modifier, vk } => {
                // CRITICAL SAFETY: Always forward hardware modifier events via CallNextHookEx
                // (never swallow hardware keys -> zero stuck-key risk). For Double+Win, forwarding
                // the second Win UP also lets Explorer naturally close Start Menu if tap 1 opened it.
                let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
                let trigger_msg = HOOK_TRIGGER_MSG.load(Ordering::Acquire);
                if target_raw != 0 && trigger_msg != 0 {
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(target_raw as *mut core::ffi::c_void)),
                            trigger_msg,
                            WPARAM(vk as usize),
                            LPARAM(modifier.as_u8() as isize),
                        )
                    };
                }
            }
        }

        unsafe { CallNextHookEx(hook, ncode, wparam, lparam) }
    }
}

/// Active Win32 global hotkey registration that cleanly unregisters on drop.
/// Uses Win32 `RegisterHotKey` for modifier combinations and F-keys, and switches seamlessly to a
/// low-level `WH_KEYBOARD_LL` hook ONLY when the user configures a standalone `Win` / `RWin` key
/// or a double-tap modifier trigger (`Double+Ctrl` / `Double+Alt` / `Double+Shift` / `Double+Win`).
#[cfg(windows)]
#[derive(Debug)]
pub struct HotKeyRegistration {
    hwnd: Option<isize>,
    id: i32,
    config: HotKeyConfig,
    status: HotKeyStatus,
    win_tap_hook: isize,
}

#[cfg(windows)]
impl HotKeyRegistration {
    /// Registers `config` directly with Win32 `RegisterHotKey` (never pre-banning shortcuts).
    pub fn register(
        hwnd: Option<windows::Win32::Foundation::HWND>,
        id: i32,
        config: HotKeyConfig,
    ) -> Self {
        Self::register_with_win_tap(hwnd, id, config, 0)
    }

    /// Registers `config`, using `win_tap_msg` posted to `hwnd` when `config` is a standalone
    /// `Win` / `RWin` tap or a double-tap modifier shortcut.
    pub fn register_with_win_tap(
        hwnd: Option<windows::Win32::Foundation::HWND>,
        id: i32,
        config: HotKeyConfig,
        win_tap_msg: u32,
    ) -> Self {
        let shortcut = config.format_shortcut();
        let hwnd_raw = hwnd.map(|h| h.0 as isize);

        if let Some(modifier) = config.double_tap {
            let (status, hook_raw) = match hwnd_raw {
                Some(target_raw) if target_raw != 0 && win_tap_msg != 0 => {
                    match win_tap_hook::install_double_tap(target_raw, win_tap_msg, modifier) {
                        Ok(raw) => (
                            HotKeyStatus {
                                active: true,
                                shortcut,
                                conflict: None,
                            },
                            raw,
                        ),
                        Err(err) => (
                            HotKeyStatus {
                                active: false,
                                shortcut: shortcut.clone(),
                                conflict: Some(format!("Failed to register {shortcut}: {err}")),
                            },
                            0,
                        ),
                    }
                }
                _ => (
                    HotKeyStatus {
                        active: false,
                        shortcut: shortcut.clone(),
                        conflict: Some(format!(
                            "Failed to register {shortcut}: host window unavailable"
                        )),
                    },
                    0,
                ),
            };
            return Self {
                hwnd: hwnd_raw,
                id,
                config,
                status,
                win_tap_hook: hook_raw,
            };
        }

        if config.is_standalone_win_key() {
            let (status, hook_raw) = match hwnd_raw {
                Some(target_raw) if target_raw != 0 && win_tap_msg != 0 => {
                    match win_tap_hook::install(
                        target_raw,
                        win_tap_msg,
                        WinTapTarget::Single(config.vk),
                    ) {
                        Ok(raw) => (
                            HotKeyStatus {
                                active: true,
                                shortcut,
                                conflict: None,
                            },
                            raw,
                        ),
                        Err(err) => (
                            HotKeyStatus {
                                active: false,
                                shortcut: shortcut.clone(),
                                conflict: Some(format!("Failed to register {shortcut}: {err}")),
                            },
                            0,
                        ),
                    }
                }
                _ => (
                    HotKeyStatus {
                        active: false,
                        shortcut: shortcut.clone(),
                        conflict: Some(format!(
                            "Failed to register {shortcut}: host window unavailable"
                        )),
                    },
                    0,
                ),
            };
            return Self {
                hwnd: hwnd_raw,
                id,
                config,
                status,
                win_tap_hook: hook_raw,
            };
        }

        use windows::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey,
        };

        let modifiers = HOT_KEY_MODIFIERS(config.modifiers) | MOD_NOREPEAT;
        let result = unsafe { RegisterHotKey(hwnd, id, modifiers, config.vk) };

        let status = match result {
            Ok(()) => HotKeyStatus {
                active: true,
                shortcut,
                conflict: None,
            },
            Err(err) => {
                let conflict_code =
                    windows::core::HRESULT::from_win32(ERROR_HOTKEY_ALREADY_REGISTERED.0);
                let conflict = if err.code() == conflict_code {
                    format!("{shortcut} is already registered by another application")
                } else {
                    format!("Failed to register {shortcut}: {err}")
                };
                HotKeyStatus {
                    active: false,
                    shortcut,
                    conflict: Some(conflict),
                }
            }
        };

        Self {
            hwnd: hwnd_raw,
            id,
            config,
            status,
            win_tap_hook: 0,
        }
    }

    pub fn status(&self) -> &HotKeyStatus {
        &self.status
    }

    pub fn config(&self) -> HotKeyConfig {
        self.config
    }

    pub fn id(&self) -> i32 {
        self.id
    }

    /// Unregisters the hotkey or low-level tap hook if currently active.
    pub fn unregister(&mut self) {
        if self.win_tap_hook != 0 {
            win_tap_hook::uninstall(self.win_tap_hook);
            self.win_tap_hook = 0;
            self.status.active = false;
            return;
        }
        if !self.status.active {
            return;
        }
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;
        let hwnd = self.hwnd.map(|raw| HWND(raw as *mut core::ffi::c_void));
        unsafe {
            let _ = UnregisterHotKey(hwnd, self.id);
        }
        self.status.active = false;
    }
}

#[cfg(windows)]
impl Drop for HotKeyRegistration {
    fn drop(&mut self) {
        self.unregister();
    }
}

/// Temporary `WH_KEYBOARD_LL` guard active only while Settings shortcut recording is open, so the
/// user can tap `Win` or `RWin` to record it without Windows popping open the Start Menu.
#[cfg(windows)]
#[derive(Debug)]
pub struct WinTapRecorderGuard {
    hhook: isize,
}

#[cfg(windows)]
impl WinTapRecorderGuard {
    pub fn install(
        target_hwnd: windows::Win32::Foundation::HWND,
        recorded_msg: u32,
    ) -> Result<Self, String> {
        let hhook =
            win_tap_hook::install(target_hwnd.0 as isize, recorded_msg, WinTapTarget::AnyWin)?;
        Ok(Self { hhook })
    }

    pub fn uninstall(&mut self) {
        if self.hhook != 0 {
            win_tap_hook::uninstall(self.hhook);
            self.hhook = 0;
        }
    }
}

#[cfg(windows)]
impl Drop for WinTapRecorderGuard {
    fn drop(&mut self) {
        self.uninstall();
    }
}

/// Config-time transient Win32 `RegisterHotKey` conflict probe for panel shortcuts
/// (called only when rendering Settings snapshots; zero hot-path overhead).
/// Returns a map of `action_id -> "occupied"` for shortcuts currently registered globally
/// by Windows or another running app (skipping Lumen's own active global hotkey).
pub fn probe_external_keybinding_conflicts(
    resolved: &[lumen_domain::keybindings::ResolvedKeybinding],
    active_global: HotKeyConfig,
    active_clipboard_global: Option<HotKeyConfig>,
) -> std::collections::BTreeMap<String, String> {
    probe_external_keybinding_conflicts_with_extra(
        resolved,
        active_global,
        active_clipboard_global,
        &[],
    )
}

/// Variant of [`probe_external_keybinding_conflicts`] that also skips Lumen's own active optional
/// global tiling hotkeys (`#166`).
pub fn probe_external_keybinding_conflicts_with_extra(
    resolved: &[lumen_domain::keybindings::ResolvedKeybinding],
    active_global: HotKeyConfig,
    active_clipboard_global: Option<HotKeyConfig>,
    extra_own_globals: &[HotKeyConfig],
) -> std::collections::BTreeMap<String, String> {
    #[cfg(windows)]
    {
        let mut conflicts = std::collections::BTreeMap::new();
        use windows::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
        };
        let conflict_code = windows::core::HRESULT::from_win32(ERROR_HOTKEY_ALREADY_REGISTERED.0);
        let mut probe_id: i32 = 0x5B00;
        for entry in resolved {
            let Some(canonical) = entry.current_canonical.as_deref() else {
                continue;
            };
            let Some(cfg) = HotKeyConfig::parse(canonical) else {
                continue;
            };
            if cfg.is_double_tap() || cfg.is_standalone_win_key() {
                continue;
            }
            if cfg == active_global
                || active_clipboard_global == Some(cfg)
                || extra_own_globals.contains(&cfg)
            {
                continue;
            }
            let is_function_key = (0x70..=0x87).contains(&cfg.vk);
            let has_global_mod = (cfg.modifiers & (MOD_CONTROL | MOD_ALT | MOD_WIN)) != 0;
            if !has_global_mod && !is_function_key {
                continue;
            }
            let id = probe_id;
            probe_id = probe_id.wrapping_add(1);
            let mods = HOT_KEY_MODIFIERS(cfg.modifiers) | MOD_NOREPEAT;
            match unsafe { RegisterHotKey(None, id, mods, cfg.vk) } {
                Ok(()) => unsafe {
                    let _ = UnregisterHotKey(None, id);
                },
                Err(err) if err.code() == conflict_code => {
                    conflicts.insert(entry.action_id.as_str().to_string(), "occupied".to_string());
                }
                Err(_) => {}
            }
        }
        conflicts
    }
    #[cfg(not(windows))]
    {
        let _ = (
            resolved,
            active_global,
            active_clipboard_global,
            extra_own_globals,
        );
        std::collections::BTreeMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_spaced_shortcuts() {
        assert_eq!(
            HotKeyConfig::parse("Alt+Space"),
            Some(HotKeyConfig::new(MOD_ALT, 0x20))
        );
        assert_eq!(
            HotKeyConfig::parse("  ctrl + shift + space "),
            Some(HotKeyConfig::new(MOD_CONTROL | MOD_SHIFT, 0x20))
        );
        assert_eq!(
            HotKeyConfig::parse("Win+Space"),
            Some(HotKeyConfig::new(MOD_WIN, 0x20))
        );
        assert_eq!(
            HotKeyConfig::parse("Ctrl+Alt+K"),
            Some(HotKeyConfig::new(MOD_CONTROL | MOD_ALT, b'K' as u32))
        );
        assert_eq!(
            HotKeyConfig::parse("Ctrl+Alt+F4"),
            Some(HotKeyConfig::new(MOD_CONTROL | MOD_ALT, 0x73))
        );
        assert_eq!(HotKeyConfig::parse("F12"), Some(HotKeyConfig::new(0, 0x7B)));
    }

    #[test]
    fn rejects_invalid_or_unmodified_key_specs() {
        assert_eq!(HotKeyConfig::parse(""), None);
        assert_eq!(HotKeyConfig::parse("   "), None);
        assert_eq!(HotKeyConfig::parse("Space"), None);
        assert_eq!(HotKeyConfig::parse("A"), None);
        assert_eq!(HotKeyConfig::parse("Alt+"), None);
        assert_eq!(HotKeyConfig::parse("+Space"), None);
        assert_eq!(HotKeyConfig::parse("Alt+A+B"), None);
        assert_eq!(HotKeyConfig::parse("Unknown+Space"), None);
        assert_eq!(HotKeyConfig::parse("Alt+UnknownKey"), None);
    }

    #[test]
    fn format_and_parse_roundtrip() {
        let configs = [
            HotKeyConfig::default(),
            HotKeyConfig::new(MOD_CONTROL | MOD_SHIFT, 0x20),
            HotKeyConfig::new(MOD_WIN | MOD_ALT, b'L' as u32),
            HotKeyConfig::new(MOD_CONTROL, 0x7B),
            HotKeyConfig::from_double_tap(DoubleTapModifier::Control),
            HotKeyConfig::from_double_tap(DoubleTapModifier::Alt),
            HotKeyConfig::from_double_tap(DoubleTapModifier::Shift),
            HotKeyConfig::from_double_tap(DoubleTapModifier::Super),
        ];
        for cfg in configs {
            let formatted = cfg.format_shortcut();
            assert_eq!(HotKeyConfig::parse(&formatted), Some(cfg), "{formatted}");
        }
    }

    #[test]
    fn parses_standalone_win_keys_and_roundtrips() {
        for spec in ["Win", "win", "LWin", "Left Win", "Super", "Meta"] {
            assert_eq!(
                HotKeyConfig::parse(spec),
                Some(HotKeyConfig::new(0, VK_LWIN)),
                "{spec}"
            );
        }
        for spec in ["RWin", "rwin", "Right Win", "right_win"] {
            assert_eq!(
                HotKeyConfig::parse(spec),
                Some(HotKeyConfig::new(0, VK_RWIN)),
                "{spec}"
            );
        }

        let left = HotKeyConfig::new(0, VK_LWIN);
        assert!(left.is_standalone_win_key());
        assert!(left.is_valid());
        assert_eq!(left.format_shortcut(), "Win");
        assert_eq!(HotKeyConfig::parse(&left.format_shortcut()), Some(left));

        let right = HotKeyConfig::new(0, VK_RWIN);
        assert!(right.is_standalone_win_key());
        assert!(right.is_valid());
        assert_eq!(right.format_shortcut(), "RWin");
        assert_eq!(HotKeyConfig::parse(&right.format_shortcut()), Some(right));

        // Reject invalid modified Win-as-key configs.
        assert!(!HotKeyConfig::new(MOD_CONTROL, VK_LWIN).is_valid());
        assert!(!HotKeyConfig::new(MOD_WIN, VK_LWIN).is_valid());
    }

    #[test]
    fn win_tap_state_machine_triggers_only_on_clean_short_tap() {
        let mut sm = WinTapStateMachine::new(WinTapTarget::Single(VK_LWIN));

        // Clean short tap triggers and masks Start Menu.
        assert_eq!(
            sm.on_key_event(true, VK_LWIN, 100, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, VK_LWIN, 240, false),
            WinTapAction::TriggerAndMaskStartMenu(VK_LWIN)
        );

        // Unconfigured RWin never triggers Single(VK_LWIN).
        assert_eq!(
            sm.on_key_event(true, VK_RWIN, 300, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, VK_RWIN, 360, false),
            WinTapAction::PassThrough
        );

        // Win+E combo (including Win key auto-repeat while held) must NOT trigger.
        assert_eq!(
            sm.on_key_event(true, VK_LWIN, 400, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(true, b'E' as u32, 430, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(true, VK_LWIN, 460, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, b'E' as u32, 490, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, VK_LWIN, 520, false),
            WinTapAction::PassThrough
        );

        // Ctrl+Win chord (other modifier already down when Win pressed) must NOT trigger.
        assert_eq!(
            sm.on_key_event(true, VK_LWIN, 600, true),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, VK_LWIN, 650, false),
            WinTapAction::PassThrough
        );

        // Win+Click (mouse button held on release) must NOT trigger.
        assert_eq!(
            sm.on_key_event(true, VK_LWIN, 700, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, VK_LWIN, 760, true),
            WinTapAction::PassThrough
        );

        // Aborted long hold (> MAX_WIN_TAP_HOLD_MS) must NOT trigger.
        assert_eq!(
            sm.on_key_event(true, VK_LWIN, 1_000, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            sm.on_key_event(false, VK_LWIN, 1_000 + MAX_WIN_TAP_HOLD_MS + 1, false),
            WinTapAction::PassThrough
        );

        // AnyWin recorder mode captures both LWin and RWin independently.
        let mut rec = WinTapStateMachine::new(WinTapTarget::AnyWin);
        assert_eq!(
            rec.on_key_event(true, VK_RWIN, 2_000, false),
            WinTapAction::PassThrough
        );
        assert_eq!(
            rec.on_key_event(false, VK_RWIN, 2_120, false),
            WinTapAction::TriggerAndMaskStartMenu(VK_RWIN)
        );
    }

    #[test]
    fn double_tap_hotkey_parse_format_serde_and_validation() {
        let cases = [
            ("Double+Ctrl", DoubleTapModifier::Control),
            ("double-ctrl", DoubleTapModifier::Control),
            ("Ctrl+Ctrl", DoubleTapModifier::Control),
            ("Double+Alt", DoubleTapModifier::Alt),
            ("Double+Shift", DoubleTapModifier::Shift),
            ("Double+Win", DoubleTapModifier::Super),
            ("double_super", DoubleTapModifier::Super),
        ];
        for (spec, expected_mod) in cases {
            let parsed = HotKeyConfig::parse(spec).unwrap_or_else(|| panic!("parse {spec}"));
            assert_eq!(parsed, HotKeyConfig::from_double_tap(expected_mod));
            assert!(parsed.is_double_tap());
            assert!(parsed.is_valid());
            assert!(!parsed.is_standalone_win_key());
            let canonical = parsed.format_shortcut();
            assert_eq!(canonical, expected_mod.canonical_windows());
            assert_eq!(HotKeyConfig::parse(&canonical), Some(parsed));

            let json = serde_json::to_string(&parsed).expect("serialize double-tap HotKeyConfig");
            let reloaded: HotKeyConfig =
                serde_json::from_str(&json).expect("deserialize double-tap HotKeyConfig");
            assert_eq!(reloaded, parsed);
        }

        // Legacy `{ modifiers, vk }` JSON without `double_tap` remains 100% compatible.
        let legacy: HotKeyConfig =
            serde_json::from_str(r#"{"modifiers":1,"vk":32}"#).expect("legacy json");
        assert_eq!(legacy, HotKeyConfig::default());
        assert!(!legacy.is_double_tap());
        let encoded_legacy = serde_json::to_string(&legacy).expect("encode legacy");
        assert!(!encoded_legacy.contains("double_tap"), "{encoded_legacy}");

        // Invalid mixed config (double_tap + non-zero modifiers/vk) is rejected by is_valid().
        assert!(
            !HotKeyConfig {
                modifiers: MOD_ALT,
                vk: 0x20,
                double_tap: Some(DoubleTapModifier::Control),
            }
            .is_valid()
        );
    }

    #[test]
    fn tap_hook_machine_double_tap_triggers_and_rejects_ctrl_c_ctrl_v() {
        let vk_cases = [
            (DoubleTapModifier::Control, VK_LCONTROL, VK_RCONTROL),
            (DoubleTapModifier::Alt, VK_LMENU, VK_RMENU),
            (DoubleTapModifier::Shift, VK_LSHIFT, VK_RSHIFT),
            (DoubleTapModifier::Super, VK_LWIN, VK_RWIN),
        ];

        for (modifier, left_vk, right_vk) in vk_cases {
            let mut machine = TapHookMachine::double_tap(modifier);
            // Clean fast double-tap triggers on 2nd key UP.
            assert_eq!(
                machine.on_key_event(true, left_vk, 1_000, false),
                TapHookAction::PassThrough
            );
            assert_eq!(
                machine.on_key_event(false, left_vk, 1_050, false),
                TapHookAction::PassThrough
            );
            assert_eq!(
                machine.on_key_event(true, right_vk, 1_150, false),
                TapHookAction::PassThrough
            );
            assert_eq!(
                machine.on_key_event(false, right_vk, 1_210, false),
                TapHookAction::TriggerDoubleTap {
                    modifier,
                    vk: right_vk
                }
            );
        }

        // Rapid Ctrl+C -> Ctrl+V within 100ms MUST NEVER trigger Double+Ctrl.
        let mut ctrl = TapHookMachine::double_tap(DoubleTapModifier::Control);
        for (is_down, vk, ts) in [
            (true, VK_LCONTROL, 100),
            (true, b'C' as u32, 115),
            (false, b'C' as u32, 130),
            (false, VK_LCONTROL, 145),
            (true, VK_LCONTROL, 165),
            (true, b'V' as u32, 180),
            (false, b'V' as u32, 195),
            (false, VK_LCONTROL, 210),
        ] {
            assert_eq!(
                ctrl.on_key_event(is_down, vk, ts, false),
                TapHookAction::PassThrough,
                "Ctrl+C -> Ctrl+V must never trigger (vk={vk}, ts={ts})"
            );
        }

        // Ctrl+Shift chord or mouse button held MUST NEVER trigger Double+Ctrl.
        let mut chord = TapHookMachine::double_tap(DoubleTapModifier::Control);
        assert_eq!(
            chord.on_key_event(true, VK_LCONTROL, 300, false),
            TapHookAction::PassThrough
        );
        assert_eq!(
            chord.on_key_event(true, VK_LSHIFT, 315, true),
            TapHookAction::PassThrough
        );
        assert_eq!(
            chord.on_key_event(false, VK_LCONTROL, 340, true),
            TapHookAction::PassThrough
        );
        assert_eq!(
            chord.on_key_event(true, VK_LCONTROL, 400, true),
            TapHookAction::PassThrough
        );
        assert_eq!(
            chord.on_key_event(false, VK_LCONTROL, 440, true),
            TapHookAction::PassThrough
        );
    }

    #[test]
    fn double_tap_ctrl_emits_single_trigger_across_mixed_sides_repeat_and_bounce() {
        let mut machine = TapHookMachine::double_tap(DoubleTapModifier::Control);
        let events = [
            // Tap 1: LControl down + auto-repeat + up (total hold 120ms <= 300ms)
            (true, VK_LCONTROL, 1_000),
            (true, VK_LCONTROL, 1_060),
            (false, VK_LCONTROL, 1_120),
            // Tap 2: RControl down + auto-repeat + up (gap 80ms, hold 90ms) -> single Trigger
            (true, VK_RCONTROL, 1_200),
            (true, VK_RCONTROL, 1_240),
            (false, VK_RCONTROL, 1_290),
            // Duplicate trailing key-up / syskeyup notifications on both Ctrl sides
            (false, VK_RCONTROL, 1_291),
            (false, VK_LCONTROL, 1_292),
            // <250ms switch bounce / rapid triple-tap (starts at +50ms, +140ms < 250ms cooldown)
            (true, VK_LCONTROL, 1_340),
            (false, VK_LCONTROL, 1_380),
            (true, VK_RCONTROL, 1_430),
            (false, VK_RCONTROL, 1_470),
        ];

        let triggers: Vec<_> = events
            .into_iter()
            .filter_map(
                |(is_down, vk, ts)| match machine.on_key_event(is_down, vk, ts, false) {
                    TapHookAction::TriggerDoubleTap { modifier, vk } => Some((modifier, vk, ts)),
                    _ => None,
                },
            )
            .collect();

        assert_eq!(
            triggers,
            vec![(DoubleTapModifier::Control, VK_RCONTROL, 1_290)],
            "mixed-side double-tap with repeat, duplicate up, and <250ms bounce must trigger once"
        );
    }

    #[test]
    fn status_view_preserves_conflict_fields() {
        let status = HotKeyStatus {
            active: false,
            shortcut: "Alt+Space".to_string(),
            conflict: Some("In use".to_string()),
        };
        let view = HotKeyStatusView::from(&status);
        assert!(!view.active);
        assert_eq!(view.shortcut, "Alt+Space");
        assert_eq!(view.conflict.as_deref(), Some("In use"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_hotkey_roundtrip_registers_and_unregisters() {
        let cfg = HotKeyConfig::parse("Ctrl+Shift+Alt+F12").unwrap();
        let mut reg = HotKeyRegistration::register(None, 0x4C55, cfg);
        assert!(
            reg.status().active || reg.status().conflict.is_some(),
            "unexpected status: {:?}",
            reg.status()
        );
        reg.unregister();
        assert!(!reg.status().active);
    }
}
