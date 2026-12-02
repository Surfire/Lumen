//! Global Win32 hotkey registration and conflict diagnostics.

use crate::protocol::HotKeyStatusView;
use serde::{Deserialize, Serialize};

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
            modifiers: 0x0001,
            vk: 0x20,
        }
    }
}

impl HotKeyConfig {
    /// Formats the modifier mask and virtual key into a human-readable shortcut label.
    pub fn format_shortcut(&self) -> String {
        let mut parts = Vec::new();
        if self.modifiers & 0x0002 != 0 {
            parts.push("Ctrl".to_string());
        }
        if self.modifiers & 0x0001 != 0 {
            parts.push("Alt".to_string());
        }
        if self.modifiers & 0x0004 != 0 {
            parts.push("Shift".to_string());
        }
        if self.modifiers & 0x0008 != 0 {
            parts.push("Win".to_string());
        }
        let key = match self.vk {
            0x20 => "Space".to_string(),
            0x41..=0x5A | 0x30..=0x39 => (self.vk as u8 as char).to_string(),
            other => format!("VK_{other:#X}"),
        };
        parts.push(key);
        parts.join("+")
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
