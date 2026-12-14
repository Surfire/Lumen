//! Cross-platform customizable keyboard shortcut registry, parser, validator,
//! conflict resolver, and differential override store (`lumen-domain`).
//!
//! Single source of truth for both macOS (`app/` via config-time FFI) and
//! Windows (`windows/` via direct Rust dependency). Hot-path keystroke
//! dispatch uses the pre-resolved O(1) `match_key` table cached in memory.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Target desktop OS controlling platform-native defaults, display symbols, and reserved keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Macos,
    Windows,
}

/// Logical UI grouping for customizable in-panel shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutCategory {
    WindowNav,
    PreviewActions,
    CopyClipboard,
    AiContext,
    QuickActions,
}

/// Stable cross-platform identifier for every customizable in-panel command shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ShortcutActionId {
    #[serde(rename = "panel.open_settings")]
    OpenSettings,
    #[serde(rename = "panel.focus_search")]
    FocusSearch,
    #[serde(rename = "panel.toggle_inline_preview")]
    ToggleInlinePreview,
    #[serde(rename = "panel.toggle_floating_preview")]
    ToggleFloatingPreview,
    #[serde(rename = "panel.toggle_context_menu")]
    ToggleContextMenu,
    #[serde(rename = "panel.alternate_action")]
    AlternateAction,
    #[serde(rename = "panel.run_as_admin")]
    RunAsAdmin,
    #[serde(rename = "panel.copy_name")]
    CopyName,
    #[serde(rename = "panel.copy_path")]
    CopyPath,
    #[serde(rename = "panel.clipboard_quick_action")]
    ClipboardQuickAction,
    #[serde(rename = "panel.ask_ai_selected")]
    AskAiSelected,
    #[serde(rename = "panel.strip_context")]
    StripContext,
    #[serde(rename = "panel.quick_action_1")]
    QuickAction1,
    #[serde(rename = "panel.quick_action_2")]
    QuickAction2,
    #[serde(rename = "panel.quick_action_3")]
    QuickAction3,
    #[serde(rename = "panel.quick_action_4")]
    QuickAction4,
}

impl ShortcutActionId {
    /// Complete ordered list of all customizable actions (UI display order).
    pub const ALL: &'static [ShortcutActionId] = &[
        Self::OpenSettings,
        Self::FocusSearch,
        Self::ToggleInlinePreview,
        Self::ToggleFloatingPreview,
        Self::ToggleContextMenu,
        Self::AlternateAction,
        Self::RunAsAdmin,
        Self::CopyName,
        Self::CopyPath,
        Self::ClipboardQuickAction,
        Self::AskAiSelected,
        Self::StripContext,
        Self::QuickAction1,
        Self::QuickAction2,
        Self::QuickAction3,
        Self::QuickAction4,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenSettings => "panel.open_settings",
            Self::FocusSearch => "panel.focus_search",
            Self::ToggleInlinePreview => "panel.toggle_inline_preview",
            Self::ToggleFloatingPreview => "panel.toggle_floating_preview",
            Self::ToggleContextMenu => "panel.toggle_context_menu",
            Self::AlternateAction => "panel.alternate_action",
            Self::RunAsAdmin => "panel.run_as_admin",
            Self::CopyName => "panel.copy_name",
            Self::CopyPath => "panel.copy_path",
            Self::ClipboardQuickAction => "panel.clipboard_quick_action",
            Self::AskAiSelected => "panel.ask_ai_selected",
            Self::StripContext => "panel.strip_context",
            Self::QuickAction1 => "panel.quick_action_1",
            Self::QuickAction2 => "panel.quick_action_2",
            Self::QuickAction3 => "panel.quick_action_3",
            Self::QuickAction4 => "panel.quick_action_4",
        }
    }

    pub fn parse_id(raw: &str) -> Option<Self> {
        match raw.trim() {
            "panel.open_settings" => Some(Self::OpenSettings),
            "panel.focus_search" => Some(Self::FocusSearch),
            "panel.toggle_inline_preview" => Some(Self::ToggleInlinePreview),
            "panel.toggle_floating_preview" => Some(Self::ToggleFloatingPreview),
            "panel.toggle_context_menu" => Some(Self::ToggleContextMenu),
            "panel.alternate_action" => Some(Self::AlternateAction),
            "panel.run_as_admin" => Some(Self::RunAsAdmin),
            "panel.copy_name" => Some(Self::CopyName),
            "panel.copy_path" => Some(Self::CopyPath),
            "panel.clipboard_quick_action" => Some(Self::ClipboardQuickAction),
            "panel.ask_ai_selected" => Some(Self::AskAiSelected),
            "panel.strip_context" => Some(Self::StripContext),
            "panel.quick_action_1" => Some(Self::QuickAction1),
            "panel.quick_action_2" => Some(Self::QuickAction2),
            "panel.quick_action_3" => Some(Self::QuickAction3),
            "panel.quick_action_4" => Some(Self::QuickAction4),
            _ => None,
        }
    }

    pub const fn category(self) -> ShortcutCategory {
        match self {
            Self::OpenSettings | Self::FocusSearch => ShortcutCategory::WindowNav,
            Self::ToggleInlinePreview
            | Self::ToggleFloatingPreview
            | Self::ToggleContextMenu
            | Self::AlternateAction
            | Self::RunAsAdmin => ShortcutCategory::PreviewActions,
            Self::CopyName | Self::CopyPath | Self::ClipboardQuickAction => {
                ShortcutCategory::CopyClipboard
            }
            Self::AskAiSelected | Self::StripContext => ShortcutCategory::AiContext,
            Self::QuickAction1 | Self::QuickAction2 | Self::QuickAction3 | Self::QuickAction4 => {
                ShortcutCategory::QuickActions
            }
        }
    }

    /// Whether this action exists on the given `platform`.
    pub const fn is_available_on(self, platform: Platform) -> bool {
        match self {
            Self::RunAsAdmin => matches!(platform, Platform::Windows),
            _ => true,
        }
    }

    /// Platform default shortcut chord (or `None` when unbound by default, e.g. macOS floating preview).
    pub const fn default_chord(self, platform: Platform) -> Option<KeyChord> {
        use CanonicalKey as K;
        match platform {
            Platform::Macos => match self {
                Self::OpenSettings => Some(KeyChord::cmd(K::Comma)),
                Self::FocusSearch => Some(KeyChord::cmd(K::L)),
                Self::ToggleInlinePreview => Some(KeyChord::cmd(K::Y)),
                Self::ToggleFloatingPreview => None,
                Self::ToggleContextMenu => Some(KeyChord::cmd(K::K)),
                Self::AlternateAction => Some(KeyChord::cmd(K::Enter)),
                Self::RunAsAdmin => None,
                Self::CopyName => Some(KeyChord::cmd_shift(K::C)),
                Self::CopyPath => Some(KeyChord::cmd_alt(K::C)),
                Self::ClipboardQuickAction => Some(KeyChord::shift(K::Enter)),
                Self::AskAiSelected => Some(KeyChord::cmd_shift(K::A)),
                Self::StripContext => Some(KeyChord::cmd_shift(K::Backspace)),
                Self::QuickAction1 => Some(KeyChord::cmd(K::Digit1)),
                Self::QuickAction2 => Some(KeyChord::cmd(K::Digit2)),
                Self::QuickAction3 => Some(KeyChord::cmd(K::Digit3)),
                Self::QuickAction4 => Some(KeyChord::cmd(K::Digit4)),
            },
            Platform::Windows => match self {
                Self::OpenSettings => Some(KeyChord::ctrl(K::Comma)),
                Self::FocusSearch => Some(KeyChord::ctrl(K::L)),
                Self::ToggleInlinePreview => Some(KeyChord::ctrl(K::Y)),
                Self::ToggleFloatingPreview => Some(KeyChord::bare(K::F4)),
                Self::ToggleContextMenu => Some(KeyChord::ctrl(K::K)),
                Self::AlternateAction => Some(KeyChord::ctrl(K::Enter)),
                Self::RunAsAdmin => Some(KeyChord::ctrl_shift(K::Enter)),
                Self::CopyName => Some(KeyChord::ctrl_shift(K::C)),
                Self::CopyPath => Some(KeyChord::ctrl_alt(K::C)),
                Self::ClipboardQuickAction => Some(KeyChord::shift(K::Enter)),
                Self::AskAiSelected => Some(KeyChord::ctrl_shift(K::A)),
                Self::StripContext => Some(KeyChord::ctrl_shift(K::Backspace)),
                Self::QuickAction1 => Some(KeyChord::ctrl(K::Digit1)),
                Self::QuickAction2 => Some(KeyChord::ctrl(K::Digit2)),
                Self::QuickAction3 => Some(KeyChord::ctrl(K::Digit3)),
                Self::QuickAction4 => Some(KeyChord::ctrl(K::Digit4)),
            },
        }
    }
}

/// Platform-neutral canonical primary key token supported for customizable shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CanonicalKey {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Space,
    Enter,
    Backspace,
    Delete,
    Comma,
    Period,
    Slash,
    Minus,
    Equal,
    Backquote,
    BracketLeft,
    BracketRight,
    Semicolon,
    Quote,
    Backslash,
}

impl CanonicalKey {
    pub const fn is_function_key(self) -> bool {
        matches!(
            self,
            Self::F1
                | Self::F2
                | Self::F3
                | Self::F4
                | Self::F5
                | Self::F6
                | Self::F7
                | Self::F8
                | Self::F9
                | Self::F10
                | Self::F11
                | Self::F12
        )
    }

    /// Canonical token serialized in storage and `match_key`.
    pub const fn canonical_token(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
            Self::F => "F",
            Self::G => "G",
            Self::H => "H",
            Self::I => "I",
            Self::J => "J",
            Self::K => "K",
            Self::L => "L",
            Self::M => "M",
            Self::N => "N",
            Self::O => "O",
            Self::P => "P",
            Self::Q => "Q",
            Self::R => "R",
            Self::S => "S",
            Self::T => "T",
            Self::U => "U",
            Self::V => "V",
            Self::W => "W",
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
            Self::Digit0 => "0",
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::Space => "Space",
            Self::Enter => "Enter",
            Self::Backspace => "Backspace",
            Self::Delete => "Delete",
            Self::Comma => ",",
            Self::Period => ".",
            Self::Slash => "/",
            Self::Minus => "-",
            Self::Equal => "=",
            Self::Backquote => "`",
            Self::BracketLeft => "[",
            Self::BracketRight => "]",
            Self::Semicolon => ";",
            Self::Quote => "'",
            Self::Backslash => "\\",
        }
    }

    /// Compact display symbol used inside inline hints (e.g. footer / context menu).
    pub const fn display_symbol(self, platform: Platform) -> &'static str {
        match (platform, self) {
            (Platform::Macos, Self::Space) => "␣",
            (Platform::Windows, Self::Space) => "Space",
            (Platform::Macos, Self::Enter) => "↵",
            (Platform::Windows, Self::Enter) => "Enter",
            (Platform::Macos, Self::Backspace) => "⌫",
            (Platform::Windows, Self::Backspace) => "Backspace",
            (Platform::Macos, Self::Delete) => "⌦",
            (Platform::Windows, Self::Delete) => "Del",
            _ => self.canonical_token(),
        }
    }

    /// Keycap badge text rendered in Settings shortcut pills.
    pub const fn keycap_token(self, platform: Platform) -> &'static str {
        match (platform, self) {
            (_, Self::Space) => "Space",
            (Platform::Macos, Self::Enter) => "↵",
            (Platform::Windows, Self::Enter) => "Enter",
            (Platform::Macos, Self::Backspace) => "⌫",
            (Platform::Windows, Self::Backspace) => "Backspace",
            (Platform::Macos, Self::Delete) => "⌦",
            (Platform::Windows, Self::Delete) => "Del",
            _ => self.canonical_token(),
        }
    }

    pub fn parse_token(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Single Unicode symbols first
        match trimmed {
            "␣" => return Some(Self::Space),
            "↵" | "↩" | "⏎" => return Some(Self::Enter),
            "⌫" => return Some(Self::Backspace),
            "⌦" => return Some(Self::Delete),
            "," => return Some(Self::Comma),
            "." => return Some(Self::Period),
            "/" => return Some(Self::Slash),
            "-" => return Some(Self::Minus),
            "=" => return Some(Self::Equal),
            "`" => return Some(Self::Backquote),
            "[" => return Some(Self::BracketLeft),
            "]" => return Some(Self::BracketRight),
            ";" => return Some(Self::Semicolon),
            "'" => return Some(Self::Quote),
            "\\" => return Some(Self::Backslash),
            _ => {}
        }

        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "a" | "keya" => Some(Self::A),
            "b" | "keyb" => Some(Self::B),
            "c" | "keyc" => Some(Self::C),
            "d" | "keyd" => Some(Self::D),
            "e" | "keye" => Some(Self::E),
            "f" | "keyf" => Some(Self::F),
            "g" | "keyg" => Some(Self::G),
            "h" | "keyh" => Some(Self::H),
            "i" | "keyi" => Some(Self::I),
            "j" | "keyj" => Some(Self::J),
            "k" | "keyk" => Some(Self::K),
            "l" | "keyl" => Some(Self::L),
            "m" | "keym" => Some(Self::M),
            "n" | "keyn" => Some(Self::N),
            "o" | "keyo" => Some(Self::O),
            "p" | "keyp" => Some(Self::P),
            "q" | "keyq" => Some(Self::Q),
            "r" | "keyr" => Some(Self::R),
            "s" | "keys" => Some(Self::S),
            "t" | "keyt" => Some(Self::T),
            "u" | "keyu" => Some(Self::U),
            "v" | "keyv" => Some(Self::V),
            "w" | "keyw" => Some(Self::W),
            "x" | "keyx" => Some(Self::X),
            "y" | "keyy" => Some(Self::Y),
            "z" | "keyz" => Some(Self::Z),
            "0" | "digit0" => Some(Self::Digit0),
            "1" | "digit1" => Some(Self::Digit1),
            "2" | "digit2" => Some(Self::Digit2),
            "3" | "digit3" => Some(Self::Digit3),
            "4" | "digit4" => Some(Self::Digit4),
            "5" | "digit5" => Some(Self::Digit5),
            "6" | "digit6" => Some(Self::Digit6),
            "7" | "digit7" => Some(Self::Digit7),
            "8" | "digit8" => Some(Self::Digit8),
            "9" | "digit9" => Some(Self::Digit9),
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            "f4" => Some(Self::F4),
            "f5" => Some(Self::F5),
            "f6" => Some(Self::F6),
            "f7" => Some(Self::F7),
            "f8" => Some(Self::F8),
            "f9" => Some(Self::F9),
            "f10" => Some(Self::F10),
            "f11" => Some(Self::F11),
            "f12" => Some(Self::F12),
            "space" | "spacebar" => Some(Self::Space),
            "enter" | "return" | "numpadenter" => Some(Self::Enter),
            "backspace" | "back" => Some(Self::Backspace),
            "delete" | "del" | "forwarddelete" => Some(Self::Delete),
            "comma" => Some(Self::Comma),
            "period" => Some(Self::Period),
            "slash" => Some(Self::Slash),
            "minus" => Some(Self::Minus),
            "equal" | "plus" => Some(Self::Equal),
            "backquote" | "grave" => Some(Self::Backquote),
            "bracketleft" => Some(Self::BracketLeft),
            "bracketright" => Some(Self::BracketRight),
            "semicolon" => Some(Self::Semicolon),
            "quote" => Some(Self::Quote),
            "backslash" => Some(Self::Backslash),
            _ => None,
        }
    }
}

/// Bitmask constants used in `KeyChord::modifier_bits()` and `match_key()`.
pub const MOD_BIT_CTRL: u8 = 1 << 0;
pub const MOD_BIT_ALT: u8 = 1 << 1;
pub const MOD_BIT_SHIFT: u8 = 1 << 2;
pub const MOD_BIT_META: u8 = 1 << 3; // Cmd on macOS, Win on Windows

/// Normalized platform-neutral keyboard chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// `Command` (`⌘`) on macOS; `Win` on Windows.
    pub meta: bool,
    pub key: CanonicalKey,
}

impl KeyChord {
    pub const fn bare(key: CanonicalKey) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
            key,
        }
    }

    pub const fn shift(key: CanonicalKey) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: true,
            meta: false,
            key,
        }
    }

    pub const fn ctrl(key: CanonicalKey) -> Self {
        Self {
            ctrl: true,
            alt: false,
            shift: false,
            meta: false,
            key,
        }
    }

    pub const fn ctrl_shift(key: CanonicalKey) -> Self {
        Self {
            ctrl: true,
            alt: false,
            shift: true,
            meta: false,
            key,
        }
    }

    pub const fn ctrl_alt(key: CanonicalKey) -> Self {
        Self {
            ctrl: true,
            alt: true,
            shift: false,
            meta: false,
            key,
        }
    }

    pub const fn cmd(key: CanonicalKey) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            meta: true,
            key,
        }
    }

    pub const fn cmd_shift(key: CanonicalKey) -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: true,
            meta: true,
            key,
        }
    }

    pub const fn cmd_alt(key: CanonicalKey) -> Self {
        Self {
            ctrl: false,
            alt: true,
            shift: false,
            meta: true,
            key,
        }
    }

    pub const fn modifier_bits(self) -> u8 {
        let mut bits = 0u8;
        if self.ctrl {
            bits |= MOD_BIT_CTRL;
        }
        if self.alt {
            bits |= MOD_BIT_ALT;
        }
        if self.shift {
            bits |= MOD_BIT_SHIFT;
        }
        if self.meta {
            bits |= MOD_BIT_META;
        }
        bits
    }

    /// Compact O(1) runtime lookup key shared between Swift and JS (`"<modbits>:<token>"`).
    pub fn match_key(self) -> String {
        format!("{}:{}", self.modifier_bits(), self.key.canonical_token())
    }

    /// Canonical serialized string for persistence (e.g. `"Cmd+Shift+C"`, `"Ctrl+Alt+C"`, `"F4"`).
    pub fn canonical_string(self, platform: Platform) -> String {
        let mut parts: Vec<&'static str> = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.meta {
            parts.push(match platform {
                Platform::Macos => "Cmd",
                Platform::Windows => "Win",
            });
        }
        parts.push(self.key.canonical_token());
        parts.join("+")
    }

    /// Human-readable compact label for inline hints, tooltips, menus, and discovery legends.
    pub fn display_label(self, platform: Platform) -> String {
        match platform {
            Platform::Macos => {
                let mut out = String::new();
                if self.ctrl {
                    out.push('⌃');
                }
                if self.alt {
                    out.push('⌥');
                }
                if self.shift {
                    out.push('⇧');
                }
                if self.meta {
                    out.push('⌘');
                }
                out.push_str(self.key.display_symbol(Platform::Macos));
                out
            }
            Platform::Windows => {
                let mut parts: Vec<&'static str> = Vec::with_capacity(5);
                if self.ctrl {
                    parts.push("Ctrl");
                }
                if self.alt {
                    parts.push("Alt");
                }
                if self.shift {
                    parts.push("Shift");
                }
                if self.meta {
                    parts.push("Win");
                }
                parts.push(self.key.display_symbol(Platform::Windows));
                parts.join("+")
            }
        }
    }

    /// Token list rendered as individual `<kbd>` / `ShortcutKeycaps` badges in Settings.
    pub fn keycap_tokens(self, platform: Platform) -> Vec<String> {
        let mut tokens: Vec<String> = Vec::with_capacity(5);
        match platform {
            Platform::Macos => {
                if self.ctrl {
                    tokens.push("⌃".to_string());
                }
                if self.alt {
                    tokens.push("⌥".to_string());
                }
                if self.shift {
                    tokens.push("⇧".to_string());
                }
                if self.meta {
                    tokens.push("⌘".to_string());
                }
                tokens.push(self.key.keycap_token(Platform::Macos).to_string());
            }
            Platform::Windows => {
                if self.ctrl {
                    tokens.push("Ctrl".to_string());
                }
                if self.alt {
                    tokens.push("Alt".to_string());
                }
                if self.shift {
                    tokens.push("Shift".to_string());
                }
                if self.meta {
                    tokens.push("Win".to_string());
                }
                tokens.push(self.key.keycap_token(Platform::Windows).to_string());
            }
        }
        tokens
    }

    /// Parses canonical specs (`"Cmd+Shift+C"`, `"Ctrl+,"`, `"F4"`), macOS glyph specs
    /// (`"⌘⇧C"`, `"⌃⌥␣"`), or alias spellings (`"Option+Return"`, `"Ctrl+Space"`).
    pub fn parse(spec: &str) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }

        // Fast path for macOS compact glyph sequences like "⌘⇧C", "⌘,", "⌥␣", "⇧↵".
        if trimmed
            .chars()
            .next()
            .is_some_and(|ch| matches!(ch, '⌃' | '⌥' | '⇧' | '⌘'))
            && !trimmed.contains('+')
        {
            let mut ctrl = false;
            let mut alt = false;
            let mut shift = false;
            let mut meta = false;
            let mut rest_idx = 0usize;
            for (idx, ch) in trimmed.char_indices() {
                match ch {
                    '⌃' => {
                        ctrl = true;
                        rest_idx = idx + ch.len_utf8();
                    }
                    '⌥' => {
                        alt = true;
                        rest_idx = idx + ch.len_utf8();
                    }
                    '⇧' => {
                        shift = true;
                        rest_idx = idx + ch.len_utf8();
                    }
                    '⌘' => {
                        meta = true;
                        rest_idx = idx + ch.len_utf8();
                    }
                    _ => break,
                }
            }
            let key = CanonicalKey::parse_token(&trimmed[rest_idx..])?;
            return Some(Self {
                ctrl,
                alt,
                shift,
                meta,
                key,
            });
        }

        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut meta = false;
        let mut key: Option<CanonicalKey> = None;

        for raw_part in trimmed.split('+') {
            let token = raw_part.trim();
            if token.is_empty() {
                return None;
            }
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "⌃" => ctrl = true,
                "alt" | "opt" | "option" | "⌥" => alt = true,
                "shift" | "⇧" => shift = true,
                "cmd" | "command" | "meta" | "super" | "win" | "⌘" => meta = true,
                _ => {
                    if key.is_some() {
                        return None;
                    }
                    key = Some(CanonicalKey::parse_token(token)?);
                }
            }
        }

        Some(Self {
            ctrl,
            alt,
            shift,
            meta,
            key: key?,
        })
    }
}

/// Typed validation and conflict failure returned when setting a panel shortcut.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum KeybindingError {
    UnknownAction {
        action_id: String,
    },
    UnsupportedOnPlatform {
        action_id: String,
    },
    InvalidSpec,
    MissingModifier,
    ShiftOnlyPrintableDisallowed,
    WinModifierDisallowedInPanel,
    ReservedTextEditing {
        label: String,
    },
    ReservedSystem {
        label: String,
    },
    ConflictsWithGlobalHotKey {
        global_label: String,
    },
    ConflictsWithAction {
        existing_action_id: String,
        existing_label: String,
    },
}

/// Conflict resolution strategy when the recorded chord matches another customizable panel action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictMode {
    /// Reject with `ConflictsWithAction` so UI can prompt the user to Swap / Replace / Cancel.
    #[default]
    Reject,
    /// Clear (`None`) the conflicting action and assign the chord to the target action.
    Replace,
    /// Swap chords between the target action and the conflicting action.
    Swap,
}

/// Persisted differential overrides map:
/// - Key absent => use platform default
/// - `Some(canonical)` => custom override
/// - `None` => explicitly unbound/disabled
pub type KeybindingOverrides = BTreeMap<String, Option<String>>;

/// Fully resolved row for UI rendering, Settings display, and O(1) runtime matching.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedKeybinding {
    pub action_id: String,
    pub category: ShortcutCategory,
    pub default_canonical: Option<String>,
    pub default_label: Option<String>,
    pub current_canonical: Option<String>,
    pub current_label: Option<String>,
    pub current_keycaps: Vec<String>,
    pub match_key: Option<String>,
    pub is_customized: bool,
    pub is_disabled: bool,
}

/// Validates whether `chord` is legal as an in-panel shortcut on `platform`
/// (independent of conflicts with other actions or the global hotkey).
pub fn validate_panel_chord(chord: KeyChord, platform: Platform) -> Result<(), KeybindingError> {
    // Windows intercepts Win+* shortcuts at the OS shell level; disallow Win modifier inside panel.
    if platform == Platform::Windows && chord.meta {
        return Err(KeybindingError::WinModifierDisallowedInPanel);
    }

    let has_primary_or_alt_or_ctrl = match platform {
        Platform::Macos => chord.meta || chord.ctrl || chord.alt,
        Platform::Windows => chord.ctrl || chord.alt,
    };

    if !has_primary_or_alt_or_ctrl {
        if chord.key.is_function_key() && !chord.shift {
            // Bare F1..F12 is allowed (e.g. F4 floating preview).
        } else if chord.key.is_function_key() && chord.shift {
            // Shift+F1..F12 is also safe for non-text function keys.
        } else if chord.shift && chord.key == CanonicalKey::Enter {
            // Shift+Enter is safe and used as default for clipboard quick action.
        } else if chord.shift {
            return Err(KeybindingError::ShiftOnlyPrintableDisallowed);
        } else {
            return Err(KeybindingError::MissingModifier);
        }
    }

    // Protect essential search-box text-editing shortcuts.
    // Note: Ctrl+Y on Windows is deliberately NOT reserved here because it is Lumen's default
    // inline preview shortcut and search input is a single-line box.
    let is_text_editing = match platform {
        Platform::Macos => {
            (chord.meta
                && !chord.ctrl
                && !chord.alt
                && !chord.shift
                && matches!(
                    chord.key,
                    CanonicalKey::C
                        | CanonicalKey::V
                        | CanonicalKey::X
                        | CanonicalKey::A
                        | CanonicalKey::Z
                ))
                || (chord.meta
                    && !chord.ctrl
                    && !chord.alt
                    && chord.shift
                    && chord.key == CanonicalKey::Z)
        }
        Platform::Windows => {
            (chord.ctrl
                && !chord.alt
                && !chord.shift
                && !chord.meta
                && matches!(
                    chord.key,
                    CanonicalKey::C
                        | CanonicalKey::V
                        | CanonicalKey::X
                        | CanonicalKey::A
                        | CanonicalKey::Z
                ))
                || (chord.ctrl
                    && !chord.alt
                    && chord.shift
                    && !chord.meta
                    && chord.key == CanonicalKey::Z)
        }
    };
    if is_text_editing {
        return Err(KeybindingError::ReservedTextEditing {
            label: chord.display_label(platform),
        });
    }

    // Protect essential OS / application window lifecycle chords.
    let is_system_reserved = match platform {
        Platform::Macos => {
            chord.meta
                && !chord.ctrl
                && !chord.alt
                && !chord.shift
                && matches!(
                    chord.key,
                    CanonicalKey::Q | CanonicalKey::H | CanonicalKey::M | CanonicalKey::W
                )
        }
        Platform::Windows => {
            chord.alt && !chord.ctrl && !chord.shift && !chord.meta && chord.key == CanonicalKey::F4
        }
    };
    if is_system_reserved {
        return Err(KeybindingError::ReservedSystem {
            label: chord.display_label(platform),
        });
    }

    Ok(())
}

/// Parses an optional global hotkey spec (e.g. `"Alt+Space"`, `"⌥␣"`, `"Cmd+Space"`).
/// Standalone `"Win"` / `"RWin"` returns `None` since it cannot collide with any panel chord.
pub fn parse_global_hotkey_for_conflict(raw: Option<&str>) -> Option<KeyChord> {
    let spec = raw?.trim();
    if spec.is_empty() {
        return None;
    }
    KeyChord::parse(spec)
}

/// Cleans and canonicalizes persisted overrides for `platform`, pruning:
/// - unknown/unsupported action IDs,
/// - invalid/reserved chords,
/// - overrides redundant with the platform default,
/// - duplicate custom bindings or bindings conflicting with `global_hotkey`.
///
/// Untouched defaults always take precedence over corrupted hand-edited overrides
/// that collide with them; valid explicit swaps (where both actions are overridden)
/// and replace-clears (where the displaced action is explicitly `None`) are preserved.
pub fn normalize_overrides(
    platform: Platform,
    overrides: &KeybindingOverrides,
    global_hotkey: Option<KeyChord>,
) -> KeybindingOverrides {
    let mut cleaned = KeybindingOverrides::new();

    // Pass 1: validate individual override entries syntactically & semantically.
    for &action in ShortcutActionId::ALL {
        if !action.is_available_on(platform) {
            continue;
        }
        let default_chord = action.default_chord(platform);
        match overrides.get(action.as_str()) {
            None => {}
            Some(None) => {
                if default_chord.is_some() {
                    cleaned.insert(action.as_str().to_string(), None);
                }
            }
            Some(Some(raw)) => {
                if let Some(chord) = KeyChord::parse(raw)
                    && validate_panel_chord(chord, platform).is_ok()
                    && global_hotkey != Some(chord)
                    && default_chord != Some(chord)
                {
                    cleaned.insert(
                        action.as_str().to_string(),
                        Some(chord.canonical_string(platform)),
                    );
                }
            }
        }
    }

    // Pass 2: fixpoint collision elimination (bounded by ShortcutActionId::ALL.len() <= 16).
    // In each iteration, untouched defaults claim their chords first; any custom override
    // colliding with an untouched default or an earlier custom override is dropped so that
    // the resulting effective keymap is guaranteed 100% collision-free even on adversarial JSON.
    for _ in 0..=ShortcutActionId::ALL.len() {
        let mut active: HashMap<KeyChord, ShortcutActionId> = HashMap::new();
        let mut dropped_any = false;

        // Stage A: register all untouched defaults first.
        for &action in ShortcutActionId::ALL {
            if !action.is_available_on(platform) || cleaned.contains_key(action.as_str()) {
                continue;
            }
            if let Some(chord) = action.default_chord(platform) {
                active.insert(chord, action);
            }
        }

        // Stage B: validate custom overrides against Stage A + earlier custom overrides.
        let mut to_drop: Vec<&'static str> = Vec::new();
        for &action in ShortcutActionId::ALL {
            if !action.is_available_on(platform) {
                continue;
            }
            let Some(Some(spec)) = cleaned.get(action.as_str()) else {
                continue;
            };
            let Some(chord) = KeyChord::parse(spec) else {
                to_drop.push(action.as_str());
                continue;
            };
            if let std::collections::hash_map::Entry::Vacant(slot) = active.entry(chord) {
                slot.insert(action);
            } else {
                to_drop.push(action.as_str());
            }
        }

        for key in to_drop {
            cleaned.remove(key);
            dropped_any = true;
        }
        if !dropped_any {
            break;
        }
    }

    cleaned
}

/// Resolves every platform-supported action into its effective chord, labels, keycaps, and match key.
pub fn resolve_all(
    platform: Platform,
    overrides: &KeybindingOverrides,
    global_hotkey: Option<KeyChord>,
) -> Vec<ResolvedKeybinding> {
    let cleaned = normalize_overrides(platform, overrides, global_hotkey);
    let mut out = Vec::new();
    for &action in ShortcutActionId::ALL {
        if !action.is_available_on(platform) {
            continue;
        }
        let default_chord = action.default_chord(platform);
        let current_chord = match cleaned.get(action.as_str()) {
            None => default_chord,
            Some(None) => None,
            Some(Some(spec)) => KeyChord::parse(spec).or(default_chord),
        };
        let is_customized = current_chord != default_chord;
        let is_disabled = current_chord.is_none();
        out.push(ResolvedKeybinding {
            action_id: action.as_str().to_string(),
            category: action.category(),
            default_canonical: default_chord.map(|c| c.canonical_string(platform)),
            default_label: default_chord.map(|c| c.display_label(platform)),
            current_canonical: current_chord.map(|c| c.canonical_string(platform)),
            current_label: current_chord.map(|c| c.display_label(platform)),
            current_keycaps: current_chord
                .map(|c| c.keycap_tokens(platform))
                .unwrap_or_default(),
            match_key: current_chord.map(|c| c.match_key()),
            is_customized,
            is_disabled,
        });
    }
    out
}

/// Checks whether a candidate **global** hotkey conflicts with any currently active in-panel action.
pub fn find_panel_conflict_for_global(
    platform: Platform,
    overrides: &KeybindingOverrides,
    candidate_global: KeyChord,
) -> Option<ShortcutActionId> {
    let resolved = resolve_all(platform, overrides, None);
    let target_match = candidate_global.match_key();
    for entry in resolved {
        if entry.match_key.as_deref() == Some(target_match.as_str()) {
            return ShortcutActionId::parse_id(&entry.action_id);
        }
    }
    None
}

/// Result of applying a single keybinding change (`set`, `clear`, or `reset`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyKeybindingResult {
    pub overrides: KeybindingOverrides,
    pub resolved: Vec<ResolvedKeybinding>,
}

/// Sets, clears (`chord_spec == None`), or swaps/replaces an in-panel shortcut in `overrides`.
pub fn apply_keybinding_change(
    platform: Platform,
    overrides: &KeybindingOverrides,
    action_id: &str,
    chord_spec: Option<&str>,
    global_hotkey: Option<KeyChord>,
    conflict_mode: ConflictMode,
) -> Result<ApplyKeybindingResult, KeybindingError> {
    let action =
        ShortcutActionId::parse_id(action_id).ok_or_else(|| KeybindingError::UnknownAction {
            action_id: action_id.to_string(),
        })?;
    if !action.is_available_on(platform) {
        return Err(KeybindingError::UnsupportedOnPlatform {
            action_id: action_id.to_string(),
        });
    }

    let mut next = normalize_overrides(platform, overrides, global_hotkey);
    let current_resolved = resolve_all(platform, &next, global_hotkey);

    // Explicit clear / unbind
    let Some(raw_spec) = chord_spec.map(str::trim).filter(|s| !s.is_empty()) else {
        if action.default_chord(platform).is_some() {
            next.insert(action.as_str().to_string(), None);
        } else {
            next.remove(action.as_str());
        }
        let resolved = resolve_all(platform, &next, global_hotkey);
        return Ok(ApplyKeybindingResult {
            overrides: next,
            resolved,
        });
    };

    let chord = KeyChord::parse(raw_spec).ok_or(KeybindingError::InvalidSpec)?;
    validate_panel_chord(chord, platform)?;

    if let Some(global) = global_hotkey
        && global == chord
    {
        return Err(KeybindingError::ConflictsWithGlobalHotKey {
            global_label: global.display_label(platform),
        });
    }

    let target_prev_chord = current_resolved
        .iter()
        .find(|r| r.action_id == action.as_str())
        .and_then(|r| r.current_canonical.as_deref())
        .and_then(KeyChord::parse);

    // Check if another panel action already owns `chord`.
    let target_match = chord.match_key();
    let conflicting = current_resolved.iter().find(|r| {
        r.action_id != action.as_str() && r.match_key.as_deref() == Some(target_match.as_str())
    });

    if let Some(conflict_entry) = conflicting {
        let conflict_action = ShortcutActionId::parse_id(&conflict_entry.action_id)
            .ok_or(KeybindingError::InvalidSpec)?;
        match conflict_mode {
            ConflictMode::Reject => {
                return Err(KeybindingError::ConflictsWithAction {
                    existing_action_id: conflict_entry.action_id.clone(),
                    existing_label: chord.display_label(platform),
                });
            }
            ConflictMode::Replace => {
                set_or_prune(&mut next, conflict_action, platform, None);
            }
            ConflictMode::Swap => {
                set_or_prune(&mut next, conflict_action, platform, target_prev_chord);
            }
        }
    }

    set_or_prune(&mut next, action, platform, Some(chord));
    let resolved = resolve_all(platform, &next, global_hotkey);
    Ok(ApplyKeybindingResult {
        overrides: next,
        resolved,
    })
}

/// Resets a single action to its platform default (unless its default chord is currently occupied
/// by another customized action, in which case `conflict_mode` decides Reject / Replace / Swap).
pub fn reset_single_keybinding(
    platform: Platform,
    overrides: &KeybindingOverrides,
    action_id: &str,
    global_hotkey: Option<KeyChord>,
    conflict_mode: ConflictMode,
) -> Result<ApplyKeybindingResult, KeybindingError> {
    let action =
        ShortcutActionId::parse_id(action_id).ok_or_else(|| KeybindingError::UnknownAction {
            action_id: action_id.to_string(),
        })?;
    if !action.is_available_on(platform) {
        return Err(KeybindingError::UnsupportedOnPlatform {
            action_id: action_id.to_string(),
        });
    }
    let default_spec = action
        .default_chord(platform)
        .map(|c| c.canonical_string(platform));
    apply_keybinding_change(
        platform,
        overrides,
        action_id,
        default_spec.as_deref(),
        global_hotkey,
        conflict_mode,
    )
}

fn set_or_prune(
    map: &mut KeybindingOverrides,
    action: ShortcutActionId,
    platform: Platform,
    chord: Option<KeyChord>,
) {
    let default_chord = action.default_chord(platform);
    if chord == default_chord {
        map.remove(action.as_str());
    } else {
        map.insert(
            action.as_str().to_string(),
            chord.map(|c| c.canonical_string(platform)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn all_platform_defaults_are_valid_and_mutually_disjoint() {
        for platform in [Platform::Macos, Platform::Windows] {
            let resolved = resolve_all(platform, &KeybindingOverrides::new(), None);
            assert!(!resolved.is_empty());
            let mut seen = HashSet::new();
            for row in &resolved {
                assert!(!row.is_customized, "{platform:?} {}", row.action_id);
                if let Some(spec) = row.default_canonical.as_deref() {
                    let chord = KeyChord::parse(spec).expect("default chord parses");
                    validate_panel_chord(chord, platform).unwrap_or_else(|e| {
                        panic!("{platform:?} {} invalid: {e:?}", row.action_id)
                    });
                    assert!(
                        seen.insert(chord.match_key()),
                        "duplicate default chord {spec} on {platform:?}"
                    );
                    assert_eq!(row.current_canonical.as_deref(), Some(spec));
                    assert_eq!(row.match_key.as_deref(), Some(chord.match_key().as_str()));
                    assert!(!row.current_keycaps.is_empty());
                } else {
                    assert!(row.is_disabled);
                    assert!(row.match_key.is_none());
                }
            }
        }
    }

    #[test]
    fn parses_canonical_and_glyph_chords_and_formats_per_platform() {
        let mac_copy_path = KeyChord::parse("⌘⌥C").expect("mac glyph");
        assert_eq!(mac_copy_path.canonical_string(Platform::Macos), "Alt+Cmd+C");
        assert_eq!(mac_copy_path.display_label(Platform::Macos), "⌥⌘C");
        assert_eq!(
            mac_copy_path.keycap_tokens(Platform::Macos),
            vec!["⌥", "⌘", "C"]
        );

        let win_strip = KeyChord::parse("Ctrl+Shift+Backspace").expect("win strip");
        assert_eq!(
            win_strip.canonical_string(Platform::Windows),
            "Ctrl+Shift+Backspace"
        );
        assert_eq!(
            win_strip.display_label(Platform::Windows),
            "Ctrl+Shift+Backspace"
        );
        assert_eq!(
            win_strip.keycap_tokens(Platform::Windows),
            vec!["Ctrl", "Shift", "Backspace"]
        );

        let comma = KeyChord::parse("Ctrl+Comma").expect("comma alias");
        assert_eq!(comma, KeyChord::parse("Ctrl+,").expect("comma literal"));
        assert_eq!(comma.canonical_string(Platform::Windows), "Ctrl+,");
    }

    #[test]
    fn rejects_text_editing_system_bare_and_win_panel_chords() {
        // Bare letter rejected
        assert_eq!(
            validate_panel_chord(KeyChord::bare(CanonicalKey::K), Platform::Macos),
            Err(KeybindingError::MissingModifier)
        );
        // Shift+printable rejected
        assert_eq!(
            validate_panel_chord(KeyChord::shift(CanonicalKey::A), Platform::Windows),
            Err(KeybindingError::ShiftOnlyPrintableDisallowed)
        );
        // Shift+Enter allowed
        assert!(
            validate_panel_chord(KeyChord::shift(CanonicalKey::Enter), Platform::Macos).is_ok()
        );
        assert!(
            validate_panel_chord(KeyChord::shift(CanonicalKey::Enter), Platform::Windows).is_ok()
        );
        // Bare F4 allowed
        assert!(validate_panel_chord(KeyChord::bare(CanonicalKey::F4), Platform::Macos).is_ok());
        assert!(validate_panel_chord(KeyChord::bare(CanonicalKey::F4), Platform::Windows).is_ok());

        // Text-editing protection
        assert!(matches!(
            validate_panel_chord(KeyChord::cmd(CanonicalKey::C), Platform::Macos),
            Err(KeybindingError::ReservedTextEditing { .. })
        ));
        assert!(matches!(
            validate_panel_chord(KeyChord::ctrl(CanonicalKey::V), Platform::Windows),
            Err(KeybindingError::ReservedTextEditing { .. })
        ));
        // Windows Ctrl+Y is allowed (default inline preview)
        assert!(validate_panel_chord(KeyChord::ctrl(CanonicalKey::Y), Platform::Windows).is_ok());

        // System reserved
        assert!(matches!(
            validate_panel_chord(KeyChord::cmd(CanonicalKey::Q), Platform::Macos),
            Err(KeybindingError::ReservedSystem { .. })
        ));
        assert!(matches!(
            validate_panel_chord(
                KeyChord {
                    ctrl: false,
                    alt: true,
                    shift: false,
                    meta: false,
                    key: CanonicalKey::F4
                },
                Platform::Windows
            ),
            Err(KeybindingError::ReservedSystem { .. })
        ));

        // Win modifier disallowed inside Windows panel
        assert_eq!(
            validate_panel_chord(
                KeyChord {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    meta: true,
                    key: CanonicalKey::K
                },
                Platform::Windows
            ),
            Err(KeybindingError::WinModifierDisallowedInPanel)
        );
    }

    #[test]
    fn conflict_reject_replace_and_swap_work_cleanly() {
        let overrides = KeybindingOverrides::new();

        // Trying to bind copy_path to copy_name's default (Ctrl+Shift+C) rejects first.
        let err = apply_keybinding_change(
            Platform::Windows,
            &overrides,
            "panel.copy_path",
            Some("Ctrl+Shift+C"),
            None,
            ConflictMode::Reject,
        )
        .unwrap_err();
        assert_eq!(
            err,
            KeybindingError::ConflictsWithAction {
                existing_action_id: "panel.copy_name".to_string(),
                existing_label: "Ctrl+Shift+C".to_string(),
            }
        );

        // Swap exchanges copy_path (Ctrl+Alt+C) and copy_name (Ctrl+Shift+C).
        let swapped = apply_keybinding_change(
            Platform::Windows,
            &overrides,
            "panel.copy_path",
            Some("Ctrl+Shift+C"),
            None,
            ConflictMode::Swap,
        )
        .expect("swap succeeds");
        assert_eq!(
            swapped.overrides.get("panel.copy_path"),
            Some(&Some("Ctrl+Shift+C".to_string()))
        );
        assert_eq!(
            swapped.overrides.get("panel.copy_name"),
            Some(&Some("Ctrl+Alt+C".to_string()))
        );

        // Swapping back prunes both overrides completely back to empty map!
        let restored = apply_keybinding_change(
            Platform::Windows,
            &swapped.overrides,
            "panel.copy_path",
            Some("Ctrl+Alt+C"),
            None,
            ConflictMode::Swap,
        )
        .expect("swap back succeeds");
        assert!(restored.overrides.is_empty());

        // Replace clears conflicting action instead of swapping.
        let replaced = apply_keybinding_change(
            Platform::Windows,
            &overrides,
            "panel.copy_path",
            Some("Ctrl+Shift+C"),
            None,
            ConflictMode::Replace,
        )
        .expect("replace succeeds");
        assert_eq!(replaced.overrides.get("panel.copy_name"), Some(&None));
        assert_eq!(
            replaced.overrides.get("panel.copy_path"),
            Some(&Some("Ctrl+Shift+C".to_string()))
        );
    }

    #[test]
    fn detects_bidirectional_conflict_with_global_hotkey() {
        let global = KeyChord::parse("Alt+Space").unwrap();
        let err = apply_keybinding_change(
            Platform::Windows,
            &KeybindingOverrides::new(),
            "panel.toggle_inline_preview",
            Some("Alt+Space"),
            Some(global),
            ConflictMode::Reject,
        )
        .unwrap_err();
        assert_eq!(
            err,
            KeybindingError::ConflictsWithGlobalHotKey {
                global_label: "Alt+Space".to_string(),
            }
        );

        // Global hotkey candidate matching open_settings (Cmd+,) is detected dynamically.
        let cmd_comma = KeyChord::cmd(CanonicalKey::Comma);
        assert_eq!(
            find_panel_conflict_for_global(Platform::Macos, &KeybindingOverrides::new(), cmd_comma),
            Some(ShortcutActionId::OpenSettings)
        );
        // Once open_settings is moved to Cmd+;, Cmd+, is freed for global hotkey use.
        let moved = apply_keybinding_change(
            Platform::Macos,
            &KeybindingOverrides::new(),
            "panel.open_settings",
            Some("Cmd+;"),
            None,
            ConflictMode::Reject,
        )
        .unwrap();
        assert_eq!(
            find_panel_conflict_for_global(Platform::Macos, &moved.overrides, cmd_comma),
            None
        );
    }

    #[test]
    fn explicit_clear_and_corrupted_override_normalization() {
        let mut raw = KeybindingOverrides::new();
        raw.insert(
            "panel.unknown_future".to_string(),
            Some("Ctrl+P".to_string()),
        );
        raw.insert("panel.run_as_admin".to_string(), Some("Cmd+R".to_string()));
        raw.insert("panel.copy_name".to_string(), Some("Cmd+C".to_string())); // reserved text editing
        raw.insert("panel.toggle_inline_preview".to_string(), None); // valid unbind
        raw.insert("panel.toggle_floating_preview".to_string(), None); // redundant with macOS default None

        let cleaned = normalize_overrides(Platform::Macos, &raw, None);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned.get("panel.toggle_inline_preview"), Some(&None));
    }

    #[test]
    fn hand_edited_collision_with_later_untouched_default_is_pruned() {
        // open_settings precedes toggle_inline_preview in ALL; hand-editing open_settings to Ctrl+Y
        // without moving/clearing toggle_inline_preview must never yield duplicate Ctrl+Y bindings.
        let mut raw = KeybindingOverrides::new();
        raw.insert(
            "panel.open_settings".to_string(),
            Some("Ctrl+Y".to_string()),
        );
        let resolved = resolve_all(Platform::Windows, &raw, None);
        let mut seen = HashSet::new();
        for row in &resolved {
            if let Some(mk) = row.match_key.as_deref() {
                assert!(seen.insert(mk.to_string()), "duplicate match_key {mk}");
            }
        }
        let open_settings = resolved
            .iter()
            .find(|r| r.action_id == "panel.open_settings")
            .unwrap();
        assert_eq!(open_settings.current_canonical.as_deref(), Some("Ctrl+,"));
    }
}
