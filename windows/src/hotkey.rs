//! Global Win32 hotkey registration and conflict diagnostics.

use crate::protocol::HotKeyStatusView;
use serde::{Deserialize, Serialize};

pub const MOD_ALT: u32 = 0x0001;
pub const MOD_CONTROL: u32 = 0x0002;
pub const MOD_SHIFT: u32 = 0x0004;
pub const MOD_WIN: u32 = 0x0008;

/// Global shortcut configuration (Win32 modifier mask + virtual-key code).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotKeyConfig {
    pub modifiers: u32,
    pub vk: u32,
}

impl Default for HotKeyConfig {
    fn default() -> Self {
        // Alt + Space (MOD_ALT = 0x0001, VK_SPACE = 0x20)
        Self {
            modifiers: MOD_ALT,
            vk: 0x20,
        }
    }
}

impl HotKeyConfig {
    /// Parses a human-readable shortcut specification such as `"Alt+Space"`,
    /// `"Ctrl+Shift+Space"`, or `"Win+Space"` into a Win32 modifier mask and virtual key.
    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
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
        let is_function_key = (0x70..=0x87).contains(&key);
        if modifiers == 0 && !is_function_key {
            return None;
        }
        Some(Self { modifiers, vk: key })
    }

    /// Formats the modifier mask and virtual key into a human-readable shortcut label.
    pub fn format_shortcut(&self) -> String {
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

/// Active Win32 global hotkey registration that cleanly unregisters on drop.
#[cfg(windows)]
#[derive(Debug)]
pub struct HotKeyRegistration {
    hwnd: Option<isize>,
    id: i32,
    config: HotKeyConfig,
    status: HotKeyStatus,
}

#[cfg(windows)]
impl HotKeyRegistration {
    /// Registers `config` directly with Win32 `RegisterHotKey` (never pre-banning shortcuts).
    pub fn register(
        hwnd: Option<windows::Win32::Foundation::HWND>,
        id: i32,
        config: HotKeyConfig,
    ) -> Self {
        use windows::Win32::Foundation::ERROR_HOTKEY_ALREADY_REGISTERED;
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey,
        };

        let shortcut = config.format_shortcut();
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
            hwnd: hwnd.map(|h| h.0 as isize),
            id,
            config,
            status,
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

    /// Unregisters the hotkey if currently active.
    pub fn unregister(&mut self) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_spaced_shortcuts() {
        assert_eq!(
            HotKeyConfig::parse("Alt+Space"),
            Some(HotKeyConfig {
                modifiers: MOD_ALT,
                vk: 0x20
            })
        );
        assert_eq!(
            HotKeyConfig::parse("  ctrl + shift + space "),
            Some(HotKeyConfig {
                modifiers: MOD_CONTROL | MOD_SHIFT,
                vk: 0x20
            })
        );
        assert_eq!(
            HotKeyConfig::parse("Win+Space"),
            Some(HotKeyConfig {
                modifiers: MOD_WIN,
                vk: 0x20
            })
        );
        assert_eq!(
            HotKeyConfig::parse("Ctrl+Alt+K"),
            Some(HotKeyConfig {
                modifiers: MOD_CONTROL | MOD_ALT,
                vk: b'K' as u32
            })
        );
        assert_eq!(
            HotKeyConfig::parse("Ctrl+Alt+F4"),
            Some(HotKeyConfig {
                modifiers: MOD_CONTROL | MOD_ALT,
                vk: 0x73
            })
        );
        assert_eq!(
            HotKeyConfig::parse("F12"),
            Some(HotKeyConfig {
                modifiers: 0,
                vk: 0x7B
            })
        );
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
            HotKeyConfig {
                modifiers: MOD_CONTROL | MOD_SHIFT,
                vk: 0x20,
            },
            HotKeyConfig {
                modifiers: MOD_WIN | MOD_ALT,
                vk: b'L' as u32,
            },
            HotKeyConfig {
                modifiers: MOD_CONTROL,
                vk: 0x7B,
            },
        ];
        for cfg in configs {
            let formatted = cfg.format_shortcut();
            assert_eq!(HotKeyConfig::parse(&formatted), Some(cfg), "{formatted}");
        }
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
