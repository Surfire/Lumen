//! Shared pure-Rust Double-Tap Modifier Hotkey state machine and canonical
//! parser/formatter for Issue #94 (`lumen-domain`).
//!
//! Single source of truth for both macOS (`app/` via C-ABI FFI) and Windows
//! (`windows/` via direct Rust dependency). Zero heap allocations, flat
//! `#[repr(C)]` POD state layout, and strict false-trigger invariants.

use core::mem::{align_of, size_of};
use serde::{Deserialize, Serialize};

/// Pressing and holding a modifier longer than this duration is treated as a hold, not a tap.
pub const DEFAULT_MAX_TAP_HOLD_MS: u64 = 300;

/// Maximum gap from tap-1 release to tap-2 press for a valid double-tap.
pub const DEFAULT_MAX_TAP_INTERVAL_MS: u64 = 350;

/// Minimum quiet period after a trigger before a new double-tap gesture may begin
/// (prevents a triple-tap from immediately re-triggering or arming a follow-up).
pub const DEFAULT_TRIGGER_COOLDOWN_MS: u64 = 250;

/// Supported modifier keys for double-tap global hotkeys.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DoubleTapModifier {
    Control = 1,
    Alt = 2,
    Shift = 3,
    Super = 4,
}

impl DoubleTapModifier {
    /// Complete ordered list of all supported double-tap modifiers.
    pub const ALL: &'static [DoubleTapModifier] =
        &[Self::Control, Self::Alt, Self::Shift, Self::Super];

    /// Raw C-ABI discriminant value (`1..=4`).
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Converts a raw C-ABI discriminant into a `DoubleTapModifier`.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Control),
            2 => Some(Self::Alt),
            3 => Some(Self::Shift),
            4 => Some(Self::Super),
            _ => None,
        }
    }

    /// Parses a bare modifier name (case-insensitive, zero-allocation), e.g.
    /// `"control"`, `"ctrl"`, `"alt"`, `"option"`, `"opt"`, `"shift"`,
    /// `"super"`, `"cmd"`, `"command"`, `"win"`, `"windows"`, `"meta"`, or
    /// single macOS modifier symbols (`"⌃"`, `"⌥"`, `"⇧"`, `"⌘"`).
    pub fn parse_modifier_name(raw: &str) -> Option<Self> {
        let token = raw.trim();
        if token.eq_ignore_ascii_case("control")
            || token.eq_ignore_ascii_case("ctrl")
            || token == "⌃"
        {
            Some(Self::Control)
        } else if token.eq_ignore_ascii_case("alt")
            || token.eq_ignore_ascii_case("option")
            || token.eq_ignore_ascii_case("opt")
            || token == "⌥"
        {
            Some(Self::Alt)
        } else if token.eq_ignore_ascii_case("shift") || token == "⇧" {
            Some(Self::Shift)
        } else if token.eq_ignore_ascii_case("super")
            || token.eq_ignore_ascii_case("cmd")
            || token.eq_ignore_ascii_case("command")
            || token.eq_ignore_ascii_case("win")
            || token.eq_ignore_ascii_case("windows")
            || token.eq_ignore_ascii_case("meta")
            || token == "⌘"
        {
            Some(Self::Super)
        } else {
            None
        }
    }

    /// Parses a canonical double-tap hotkey string (case-insensitive, zero-allocation).
    ///
    /// Accepts:
    /// - `"double+<mod>"`, `"double-<mod>"`, `"double_<mod>"`, `"double <mod>"`
    ///   (e.g. `"double+ctrl"`, `"double-ctrl"`, `"double_ctrl"`, `"double+control"`,
    ///   `"double+alt"`, `"double+option"`, `"double+opt"`, `"double+shift"`,
    ///   `"double+cmd"`, `"double+command"`, `"double+win"`, `"double+super"`, `"double+meta"`)
    /// - Repeated modifier form `"<mod>+<mod>"` / `"<mod>-<mod>"` / `"<mod>_<mod>"`
    ///   (e.g. `"ctrl+ctrl"`, `"alt+alt"`, `"shift+shift"`, `"cmd+cmd"`, `"win+win"`)
    /// - macOS doubled modifier glyphs (`"⌃⌃"`, `"⌥⌥"`, `"⇧⇧"`, `"⌘⌘"`).
    ///
    /// Rejects bare modifier names (`"ctrl"`, `"win"`), multi-modifier chords (`"ctrl+shift"`),
    /// and modifier+key combos (`"ctrl+c"`, `"alt+space"`).
    pub fn parse_canonical(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match trimmed {
            "⌃⌃" => return Some(Self::Control),
            "⌥⌥" => return Some(Self::Alt),
            "⇧⇧" => return Some(Self::Shift),
            "⌘⌘" => return Some(Self::Super),
            _ => {}
        }

        let (lhs, rhs) = split_two_tokens(trimmed)?;
        if lhs.eq_ignore_ascii_case("double") {
            return Self::parse_modifier_name(rhs);
        }

        let first = Self::parse_modifier_name(lhs)?;
        let second = Self::parse_modifier_name(rhs)?;
        if first == second { Some(first) } else { None }
    }

    /// Canonical Windows config/display string.
    pub const fn canonical_windows(self) -> &'static str {
        match self {
            Self::Control => "Double+Ctrl",
            Self::Alt => "Double+Alt",
            Self::Shift => "Double+Shift",
            Self::Super => "Double+Win",
        }
    }

    /// Canonical macOS config string.
    pub const fn canonical_macos(self) -> &'static str {
        match self {
            Self::Control => "Double+Ctrl",
            Self::Alt => "Double+Option",
            Self::Shift => "Double+Shift",
            Self::Super => "Double+Cmd",
        }
    }

    /// Compact macOS display badge.
    pub const fn display_macos(self) -> &'static str {
        match self {
            Self::Control => "⌃⌃",
            Self::Alt => "⌥⌥",
            Self::Shift => "⇧⇧",
            Self::Super => "⌘⌘",
        }
    }
}

fn split_two_tokens(s: &str) -> Option<(&str, &str)> {
    for sep in ['+', '-', '_'] {
        if let Some((lhs, rhs)) = s.split_once(sep) {
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            if lhs.is_empty() || rhs.is_empty() {
                return None;
            }
            return Some((lhs, rhs));
        }
    }
    let mut parts = s.split_whitespace();
    let lhs = parts.next()?;
    let rhs = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some((lhs, rhs))
}

/// Input event fed to [`DoubleTapState::step`].
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleTapEventKind {
    /// Target modifier key transitioned to down (or auto-repeated while held).
    TargetDown = 1,
    /// Target modifier key transitioned to up.
    TargetUp = 2,
    /// Any non-target modifier key, normal key (`C`, `V`, `Space`, ...), or mouse button down.
    Interrupt = 3,
}

impl DoubleTapEventKind {
    /// Raw C-ABI discriminant value (`1..=3`).
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Converts a raw C-ABI discriminant into a `DoubleTapEventKind`.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::TargetDown),
            2 => Some(Self::TargetUp),
            3 => Some(Self::Interrupt),
            _ => None,
        }
    }
}

/// Action returned by [`DoubleTapState::step`].
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleTapAction {
    None = 0,
    Trigger = 1,
}

impl DoubleTapAction {
    /// Raw C-ABI discriminant value (`0..=1`).
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Converts a raw C-ABI discriminant into a `DoubleTapAction`.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::None),
            1 => Some(Self::Trigger),
            _ => None,
        }
    }
}

/// Internal phase of [`DoubleTapState`], stored as `u8` for flat C-ABI layout.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleTapPhase {
    Idle = 0,
    FirstDown = 1,
    WaitSecondDown = 2,
    SecondDown = 3,
    DisarmedWhileHeld = 4,
}

impl DoubleTapPhase {
    /// Raw C-ABI discriminant value (`0..=4`).
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Converts a raw C-ABI discriminant into a `DoubleTapPhase`.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Idle),
            1 => Some(Self::FirstDown),
            2 => Some(Self::WaitSecondDown),
            3 => Some(Self::SecondDown),
            4 => Some(Self::DisarmedWhileHeld),
            _ => None,
        }
    }
}

/// Flat C-ABI-compatible POD state machine for double-tap modifier hotkeys.
///
/// Designed for zero-allocation calls from both Rust (`windows/`) and Swift (`app/` via FFI).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DoubleTapState {
    pub target: u8,
    pub phase: u8,
    pub has_triggered: u8,
    pub _pad: [u8; 5],
    pub first_down_ms: u64,
    pub first_up_ms: u64,
    pub second_down_ms: u64,
    pub last_trigger_ms: u64,
    pub max_hold_ms: u64,
    pub max_interval_ms: u64,
    pub cooldown_ms: u64,
}

const _: () = assert!(size_of::<DoubleTapState>() == 64);
const _: () = assert!(align_of::<DoubleTapState>() == 8);

impl DoubleTapState {
    /// Creates a new state machine for `target` with default timing thresholds.
    pub const fn new(target: DoubleTapModifier) -> Self {
        Self::with_timings(
            target,
            DEFAULT_MAX_TAP_HOLD_MS,
            DEFAULT_MAX_TAP_INTERVAL_MS,
            DEFAULT_TRIGGER_COOLDOWN_MS,
        )
    }

    /// Creates a new state machine with custom hold, inter-tap interval, and cooldown budgets.
    pub const fn with_timings(
        target: DoubleTapModifier,
        max_hold_ms: u64,
        max_interval_ms: u64,
        cooldown_ms: u64,
    ) -> Self {
        Self {
            target: target as u8,
            phase: DoubleTapPhase::Idle as u8,
            has_triggered: 0,
            _pad: [0; 5],
            first_down_ms: 0,
            first_up_ms: 0,
            second_down_ms: 0,
            last_trigger_ms: 0,
            max_hold_ms,
            max_interval_ms,
            cooldown_ms,
        }
    }

    /// Returns the configured target modifier, or `None` if the raw `target` byte is invalid.
    pub const fn target_modifier(&self) -> Option<DoubleTapModifier> {
        DoubleTapModifier::from_u8(self.target)
    }

    /// Returns the current phase enum, or `None` if the raw `phase` byte is invalid.
    pub const fn current_phase(&self) -> Option<DoubleTapPhase> {
        DoubleTapPhase::from_u8(self.phase)
    }

    /// Resets transient phase, trigger history, and timestamps while preserving
    /// `target` and timing configuration (`max_hold_ms`, `max_interval_ms`, `cooldown_ms`).
    pub fn reset(&mut self) {
        self.phase = DoubleTapPhase::Idle as u8;
        self.has_triggered = 0;
        self.first_down_ms = 0;
        self.first_up_ms = 0;
        self.second_down_ms = 0;
        self.last_trigger_ms = 0;
    }

    #[inline]
    fn enter_idle(&mut self) {
        self.phase = DoubleTapPhase::Idle as u8;
        self.first_down_ms = 0;
        self.first_up_ms = 0;
        self.second_down_ms = 0;
    }

    #[inline]
    fn enter_disarmed(&mut self) {
        self.phase = DoubleTapPhase::DisarmedWhileHeld as u8;
        self.first_down_ms = 0;
        self.first_up_ms = 0;
        self.second_down_ms = 0;
    }

    #[inline]
    fn enter_first_down(&mut self, now_ms: u64) {
        self.phase = DoubleTapPhase::FirstDown as u8;
        self.first_down_ms = now_ms;
        self.first_up_ms = 0;
        self.second_down_ms = 0;
    }

    #[inline]
    fn in_cooldown(&self, now_ms: u64) -> bool {
        self.has_triggered != 0
            && self.cooldown_ms > 0
            && now_ms.saturating_sub(self.last_trigger_ms) < self.cooldown_ms
    }

    /// Advances the state machine by one input event.
    ///
    /// - `now_ms`: monotonic millisecond timestamp (non-monotonic glitches handled defensively
    ///   via `saturating_sub`, and `now_ms == 0` is fully supported via `has_triggered`).
    /// - `other_modifier_or_mouse_down`: `true` whenever any non-target modifier key or mouse
    ///   button is currently held down.
    pub fn step(
        &mut self,
        event: DoubleTapEventKind,
        now_ms: u64,
        other_modifier_or_mouse_down: bool,
    ) -> DoubleTapAction {
        if DoubleTapModifier::from_u8(self.target).is_none() {
            self.enter_idle();
            return DoubleTapAction::None;
        }

        let Some(phase) = DoubleTapPhase::from_u8(self.phase) else {
            self.enter_idle();
            return DoubleTapAction::None;
        };

        match phase {
            DoubleTapPhase::Idle => match event {
                DoubleTapEventKind::TargetDown => {
                    if other_modifier_or_mouse_down || self.in_cooldown(now_ms) {
                        self.enter_disarmed();
                    } else {
                        self.enter_first_down(now_ms);
                    }
                    DoubleTapAction::None
                }
                DoubleTapEventKind::TargetUp | DoubleTapEventKind::Interrupt => {
                    DoubleTapAction::None
                }
            },
            DoubleTapPhase::FirstDown => match event {
                DoubleTapEventKind::TargetDown => {
                    // OS key auto-repeat while held: preserve first_down_ms unless another
                    // modifier or mouse button became held.
                    if other_modifier_or_mouse_down {
                        self.enter_disarmed();
                    }
                    DoubleTapAction::None
                }
                DoubleTapEventKind::Interrupt => {
                    self.enter_disarmed();
                    DoubleTapAction::None
                }
                DoubleTapEventKind::TargetUp => {
                    if other_modifier_or_mouse_down
                        || now_ms.saturating_sub(self.first_down_ms) > self.max_hold_ms
                    {
                        self.enter_idle();
                    } else {
                        self.phase = DoubleTapPhase::WaitSecondDown as u8;
                        self.first_up_ms = now_ms;
                    }
                    DoubleTapAction::None
                }
            },
            DoubleTapPhase::WaitSecondDown => match event {
                DoubleTapEventKind::Interrupt | DoubleTapEventKind::TargetUp => {
                    self.enter_idle();
                    DoubleTapAction::None
                }
                DoubleTapEventKind::TargetDown => {
                    if other_modifier_or_mouse_down {
                        self.enter_disarmed();
                    } else if now_ms.saturating_sub(self.first_up_ms) > self.max_interval_ms {
                        // Too slow for tap 2: start a fresh tap 1 so two slow taps followed by
                        // a quick 3rd tap naturally trigger as taps 2+3.
                        self.enter_first_down(now_ms);
                    } else {
                        self.phase = DoubleTapPhase::SecondDown as u8;
                        self.second_down_ms = now_ms;
                    }
                    DoubleTapAction::None
                }
            },
            DoubleTapPhase::SecondDown => match event {
                DoubleTapEventKind::TargetDown => {
                    // OS key auto-repeat while held: preserve second_down_ms unless another
                    // modifier or mouse button became held.
                    if other_modifier_or_mouse_down {
                        self.enter_disarmed();
                    }
                    DoubleTapAction::None
                }
                DoubleTapEventKind::Interrupt => {
                    self.enter_disarmed();
                    DoubleTapAction::None
                }
                DoubleTapEventKind::TargetUp => {
                    if other_modifier_or_mouse_down
                        || now_ms.saturating_sub(self.second_down_ms) > self.max_hold_ms
                    {
                        self.enter_idle();
                        DoubleTapAction::None
                    } else {
                        self.enter_idle();
                        self.has_triggered = 1;
                        self.last_trigger_ms = now_ms;
                        DoubleTapAction::Trigger
                    }
                }
            },
            DoubleTapPhase::DisarmedWhileHeld => match event {
                DoubleTapEventKind::TargetUp => {
                    self.enter_idle();
                    DoubleTapAction::None
                }
                DoubleTapEventKind::TargetDown | DoubleTapEventKind::Interrupt => {
                    DoubleTapAction::None
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(state: &mut DoubleTapState, down_ms: u64, up_ms: u64) -> DoubleTapAction {
        assert_eq!(
            state.step(DoubleTapEventKind::TargetDown, down_ms, false),
            DoubleTapAction::None
        );
        state.step(DoubleTapEventKind::TargetUp, up_ms, false)
    }

    #[test]
    fn valid_fast_double_tap_triggers_once_for_all_modifiers() {
        for &modifier in DoubleTapModifier::ALL {
            let mut st = DoubleTapState::new(modifier);
            assert_eq!(st.target_modifier(), Some(modifier));
            assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));

            assert_eq!(tap(&mut st, 1000, 1060), DoubleTapAction::None);
            assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));

            assert_eq!(
                st.step(DoubleTapEventKind::TargetDown, 1180, false),
                DoubleTapAction::None
            );
            assert_eq!(st.current_phase(), Some(DoubleTapPhase::SecondDown));

            assert_eq!(
                st.step(DoubleTapEventKind::TargetUp, 1240, false),
                DoubleTapAction::Trigger
            );
            assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));
            assert_eq!(st.has_triggered, 1);
            assert_eq!(st.last_trigger_ms, 1240);
        }
    }

    #[test]
    fn rapid_ctrl_c_then_ctrl_v_within_100ms_never_triggers() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        // Ctrl+C (0..40ms)
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 0, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::Interrupt, 15, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 40, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));

        // Ctrl+V immediately after (60..100ms)
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 60, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::Interrupt, 75, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 100, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));
    }

    #[test]
    fn ctrl_tap_followed_immediately_by_ctrl_v_never_triggers() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(tap(&mut st, 100, 140), DoubleTapAction::None);
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));

        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 200, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::Interrupt, 220, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 250, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));
    }

    #[test]
    fn ctrl_tap_then_normal_key_then_ctrl_tap_never_triggers() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(tap(&mut st, 100, 140), DoubleTapAction::None);
        assert_eq!(
            st.step(DoubleTapEventKind::Interrupt, 180, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));
        assert_eq!(tap(&mut st, 220, 260), DoubleTapAction::None);
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));
    }

    #[test]
    fn ctrl_click_mouse_down_never_triggers() {
        // Case 1: mouse down emits Interrupt during tap 1
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 100, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::Interrupt, 130, true),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 160, false),
            DoubleTapAction::None
        );
        assert_eq!(tap(&mut st, 220, 260), DoubleTapAction::None);

        // Case 2: mouse already held when target goes down
        let mut st2 = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(
            st2.step(DoubleTapEventKind::TargetDown, 100, true),
            DoubleTapAction::None
        );
        assert_eq!(st2.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st2.step(DoubleTapEventKind::TargetUp, 140, true),
            DoubleTapAction::None
        );
        assert_eq!(tap(&mut st2, 200, 240), DoubleTapAction::None);

        // Case 3: mouse becomes held before TargetUp on tap 2
        let mut st3 = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(tap(&mut st3, 100, 140), DoubleTapAction::None);
        assert_eq!(
            st3.step(DoubleTapEventKind::TargetDown, 200, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st3.step(DoubleTapEventKind::TargetUp, 240, true),
            DoubleTapAction::None
        );
        assert_eq!(st3.current_phase(), Some(DoubleTapPhase::Idle));
    }

    #[test]
    fn ctrl_shift_chord_never_triggers() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        // Ctrl down -> Shift down (Interrupt + other=true) -> Ctrl up, repeated twice rapidly
        for base in [100u64, 250u64] {
            assert_eq!(
                st.step(DoubleTapEventKind::TargetDown, base, false),
                DoubleTapAction::None
            );
            assert_eq!(
                st.step(DoubleTapEventKind::Interrupt, base + 20, true),
                DoubleTapAction::None
            );
            assert_eq!(
                st.step(DoubleTapEventKind::TargetUp, base + 50, true),
                DoubleTapAction::None
            );
        }

        // Shift held first, then Ctrl pressed twice rapidly
        let mut st2 = DoubleTapState::new(DoubleTapModifier::Control);
        for base in [100u64, 200u64] {
            assert_eq!(
                st2.step(DoubleTapEventKind::TargetDown, base, true),
                DoubleTapAction::None
            );
            assert_eq!(
                st2.step(DoubleTapEventKind::TargetUp, base + 40, true),
                DoubleTapAction::None
            );
        }
    }

    #[test]
    fn long_hold_boundary_on_tap1_and_tap2() {
        // Exact 300ms hold on both taps triggers
        let mut exact = DoubleTapState::new(DoubleTapModifier::Alt);
        assert_eq!(tap(&mut exact, 1000, 1300), DoubleTapAction::None);
        assert_eq!(tap(&mut exact, 1400, 1700), DoubleTapAction::Trigger);

        // 301ms hold on tap 1 never arms tap 1
        let mut hold1 = DoubleTapState::new(DoubleTapModifier::Alt);
        assert_eq!(tap(&mut hold1, 1000, 1301), DoubleTapAction::None);
        assert_eq!(hold1.current_phase(), Some(DoubleTapPhase::Idle));
        assert_eq!(tap(&mut hold1, 1350, 1400), DoubleTapAction::None);
        assert_eq!(hold1.current_phase(), Some(DoubleTapPhase::WaitSecondDown));

        // 301ms hold on tap 2 never triggers
        let mut hold2 = DoubleTapState::new(DoubleTapModifier::Alt);
        assert_eq!(tap(&mut hold2, 1000, 1050), DoubleTapAction::None);
        assert_eq!(tap(&mut hold2, 1150, 1451), DoubleTapAction::None);
        assert_eq!(hold2.current_phase(), Some(DoubleTapPhase::Idle));
    }

    #[test]
    fn slow_gap_starts_fresh_tap1_so_quick_third_tap_triggers() {
        // Exact 350ms gap triggers
        let mut exact = DoubleTapState::new(DoubleTapModifier::Shift);
        assert_eq!(tap(&mut exact, 1000, 1050), DoubleTapAction::None);
        assert_eq!(tap(&mut exact, 1400, 1450), DoubleTapAction::Trigger);

        // 351ms gap resets tap 2 into fresh tap 1; quick 3rd tap (200ms later) triggers!
        let mut slow_then_fast = DoubleTapState::new(DoubleTapModifier::Shift);
        assert_eq!(tap(&mut slow_then_fast, 1000, 1050), DoubleTapAction::None);
        assert_eq!(tap(&mut slow_then_fast, 1401, 1451), DoubleTapAction::None);
        assert_eq!(
            slow_then_fast.current_phase(),
            Some(DoubleTapPhase::WaitSecondDown)
        );
        assert_eq!(
            tap(&mut slow_then_fast, 1651, 1701),
            DoubleTapAction::Trigger
        );
    }

    #[test]
    fn auto_repeat_target_down_within_budget_triggers_and_preserves_hold_start() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Super);
        // Tap 1 with OS auto-repeat events while held (total hold 240ms <= 300ms)
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 1000, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 1120, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 1200, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 1240, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));

        // Tap 2 with OS auto-repeat events while held (total hold 250ms <= 300ms)
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 1400, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 1520, false),
            DoubleTapAction::None
        );
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 1650, false),
            DoubleTapAction::Trigger
        );

        // Auto-repeat must NOT reset first_down_ms to disguise a >300ms hold
        let mut long_repeat = DoubleTapState::new(DoubleTapModifier::Super);
        assert_eq!(
            long_repeat.step(DoubleTapEventKind::TargetDown, 1000, false),
            DoubleTapAction::None
        );
        assert_eq!(
            long_repeat.step(DoubleTapEventKind::TargetDown, 1250, false),
            DoubleTapAction::None
        );
        assert_eq!(
            long_repeat.step(DoubleTapEventKind::TargetUp, 1301, false),
            DoubleTapAction::None
        );
        assert_eq!(long_repeat.current_phase(), Some(DoubleTapPhase::Idle));

        // Auto-repeat with other_modifier_or_mouse_down=true disarms cleanly
        let mut repeat_chord = DoubleTapState::new(DoubleTapModifier::Super);
        assert_eq!(tap(&mut repeat_chord, 100, 140), DoubleTapAction::None);
        assert_eq!(
            repeat_chord.step(DoubleTapEventKind::TargetDown, 200, false),
            DoubleTapAction::None
        );
        assert_eq!(
            repeat_chord.step(DoubleTapEventKind::TargetDown, 220, true),
            DoubleTapAction::None
        );
        assert_eq!(
            repeat_chord.current_phase(),
            Some(DoubleTapPhase::DisarmedWhileHeld)
        );
        assert_eq!(
            repeat_chord.step(DoubleTapEventKind::TargetUp, 250, false),
            DoubleTapAction::None
        );
    }

    #[test]
    fn triple_tap_within_cooldown_triggers_once_and_respects_boundary() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        // Tap 1 & Tap 2 -> triggers at t=260
        assert_eq!(tap(&mut st, 100, 140), DoubleTapAction::None);
        assert_eq!(tap(&mut st, 220, 260), DoubleTapAction::Trigger);

        // Tap 3 at t=340..380 (80ms < 250ms cooldown) -> disarmed, does NOT fire or arm tap 1
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 340, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 380, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));

        // Still inside cooldown at 260 + 249 = 509ms
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 509, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 520, false),
            DoubleTapAction::None
        );

        // Cooldown expires at 260 + 250 = 510ms; new double-tap starting at 550ms works
        assert_eq!(tap(&mut st, 550, 590), DoubleTapAction::None);
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));
        assert_eq!(tap(&mut st, 650, 690), DoubleTapAction::Trigger);

        // Zero cooldown allows immediate back-to-back double-taps
        let mut no_cd = DoubleTapState::with_timings(
            DoubleTapModifier::Control,
            DEFAULT_MAX_TAP_HOLD_MS,
            DEFAULT_MAX_TAP_INTERVAL_MS,
            0,
        );
        assert_eq!(tap(&mut no_cd, 100, 120), DoubleTapAction::None);
        assert_eq!(tap(&mut no_cd, 150, 170), DoubleTapAction::Trigger);
        assert_eq!(tap(&mut no_cd, 170, 180), DoubleTapAction::None);
        assert_eq!(tap(&mut no_cd, 190, 200), DoubleTapAction::Trigger);
    }

    #[test]
    fn stray_target_up_in_wait_second_down_returns_to_idle() {
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(tap(&mut st, 100, 140), DoubleTapAction::None);
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 180, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::Idle));
        // Subsequent single tap starts fresh tap 1 rather than triggering
        assert_eq!(tap(&mut st, 200, 240), DoubleTapAction::None);
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::WaitSecondDown));
    }

    #[test]
    fn zero_timestamp_and_non_monotonic_clock_handled_cleanly() {
        // Triggering at now_ms == 0 must set has_triggered = 1 and still enforce cooldown!
        let mut st = DoubleTapState::new(DoubleTapModifier::Control);
        assert_eq!(tap(&mut st, 0, 0), DoubleTapAction::None);
        assert_eq!(tap(&mut st, 0, 0), DoubleTapAction::Trigger);
        assert_eq!(st.has_triggered, 1);
        assert_eq!(st.last_trigger_ms, 0);

        // Tap at t=100ms (< 250ms cooldown from t=0) is suppressed
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 100, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 120, false),
            DoubleTapAction::None
        );

        // Tap at t=250ms starts a fresh gesture
        assert_eq!(tap(&mut st, 250, 280), DoubleTapAction::None);
        assert_eq!(tap(&mut st, 320, 350), DoubleTapAction::Trigger);

        // Backward clock jump (now_ms < last_trigger_ms) never underflows or panics
        assert_eq!(
            st.step(DoubleTapEventKind::TargetDown, 100, false),
            DoubleTapAction::None
        );
        assert_eq!(st.current_phase(), Some(DoubleTapPhase::DisarmedWhileHeld));
        assert_eq!(
            st.step(DoubleTapEventKind::TargetUp, 50, false),
            DoubleTapAction::None
        );
    }

    #[test]
    fn reset_and_invalid_ffi_bytes_are_safe() {
        let mut st = DoubleTapState::with_timings(DoubleTapModifier::Alt, 250, 300, 200);
        assert_eq!(tap(&mut st, 100, 140), DoubleTapAction::None);
        assert_eq!(tap(&mut st, 200, 240), DoubleTapAction::Trigger);
        st.reset();
        assert_eq!(
            st,
            DoubleTapState::with_timings(DoubleTapModifier::Alt, 250, 300, 200)
        );

        // Zero-initialized FFI state (target = 0) fails closed
        let mut zeroed = DoubleTapState {
            target: 0,
            phase: 0,
            has_triggered: 0,
            _pad: [0; 5],
            first_down_ms: 0,
            first_up_ms: 0,
            second_down_ms: 0,
            last_trigger_ms: 0,
            max_hold_ms: 300,
            max_interval_ms: 350,
            cooldown_ms: 250,
        };
        assert_eq!(tap(&mut zeroed, 0, 10), DoubleTapAction::None);
        assert_eq!(tap(&mut zeroed, 20, 30), DoubleTapAction::None);

        // Corrupt phase recovers to Idle without panicking
        let mut corrupt = DoubleTapState::new(DoubleTapModifier::Control);
        corrupt.phase = 99;
        assert_eq!(
            corrupt.step(DoubleTapEventKind::TargetDown, 100, false),
            DoubleTapAction::None
        );
        assert_eq!(corrupt.current_phase(), Some(DoubleTapPhase::Idle));
    }

    #[test]
    fn canonical_parser_and_formatter_round_trips() {
        for &m in DoubleTapModifier::ALL {
            assert_eq!(DoubleTapModifier::from_u8(m.as_u8()), Some(m));
            assert_eq!(
                DoubleTapModifier::parse_canonical(m.canonical_windows()),
                Some(m)
            );
            assert_eq!(
                DoubleTapModifier::parse_canonical(m.canonical_macos()),
                Some(m)
            );
            assert_eq!(
                DoubleTapModifier::parse_canonical(m.display_macos()),
                Some(m)
            );
            let json = serde_json::to_string(&m).unwrap();
            let back: DoubleTapModifier = serde_json::from_str(&json).unwrap();
            assert_eq!(back, m);
        }

        // Exact expected labels
        assert_eq!(
            DoubleTapModifier::Control.canonical_windows(),
            "Double+Ctrl"
        );
        assert_eq!(DoubleTapModifier::Alt.canonical_windows(), "Double+Alt");
        assert_eq!(DoubleTapModifier::Shift.canonical_windows(), "Double+Shift");
        assert_eq!(DoubleTapModifier::Super.canonical_windows(), "Double+Win");

        assert_eq!(DoubleTapModifier::Control.canonical_macos(), "Double+Ctrl");
        assert_eq!(DoubleTapModifier::Alt.canonical_macos(), "Double+Option");
        assert_eq!(DoubleTapModifier::Shift.canonical_macos(), "Double+Shift");
        assert_eq!(DoubleTapModifier::Super.canonical_macos(), "Double+Cmd");

        assert_eq!(DoubleTapModifier::Control.display_macos(), "⌃⌃");
        assert_eq!(DoubleTapModifier::Alt.display_macos(), "⌥⌥");
        assert_eq!(DoubleTapModifier::Shift.display_macos(), "⇧⇧");
        assert_eq!(DoubleTapModifier::Super.display_macos(), "⌘⌘");

        // All accepted canonical aliases
        let accepted = [
            ("double+ctrl", DoubleTapModifier::Control),
            ("DOUBLE+CTRL", DoubleTapModifier::Control),
            ("double-ctrl", DoubleTapModifier::Control),
            ("double_ctrl", DoubleTapModifier::Control),
            ("double ctrl", DoubleTapModifier::Control),
            ("  Double + Ctrl  ", DoubleTapModifier::Control),
            ("ctrl+ctrl", DoubleTapModifier::Control),
            ("double+control", DoubleTapModifier::Control),
            ("double+alt", DoubleTapModifier::Alt),
            ("double+option", DoubleTapModifier::Alt),
            ("double+opt", DoubleTapModifier::Alt),
            ("alt+alt", DoubleTapModifier::Alt),
            ("option-option", DoubleTapModifier::Alt),
            ("double+shift", DoubleTapModifier::Shift),
            ("shift+shift", DoubleTapModifier::Shift),
            ("double+cmd", DoubleTapModifier::Super),
            ("double+command", DoubleTapModifier::Super),
            ("double+win", DoubleTapModifier::Super),
            ("double+windows", DoubleTapModifier::Super),
            ("double+super", DoubleTapModifier::Super),
            ("double+meta", DoubleTapModifier::Super),
            ("cmd+cmd", DoubleTapModifier::Super),
            ("win+win", DoubleTapModifier::Super),
        ];
        for (raw, expected) in accepted {
            assert_eq!(
                DoubleTapModifier::parse_canonical(raw),
                Some(expected),
                "expected `{raw}` to parse as {expected:?}"
            );
        }

        // Bare names work in parse_modifier_name, MUST be rejected by parse_canonical
        let bare = [
            ("control", DoubleTapModifier::Control),
            ("ctrl", DoubleTapModifier::Control),
            ("CTRL", DoubleTapModifier::Control),
            ("alt", DoubleTapModifier::Alt),
            ("option", DoubleTapModifier::Alt),
            ("opt", DoubleTapModifier::Alt),
            ("shift", DoubleTapModifier::Shift),
            ("super", DoubleTapModifier::Super),
            ("cmd", DoubleTapModifier::Super),
            ("command", DoubleTapModifier::Super),
            ("win", DoubleTapModifier::Super),
            ("meta", DoubleTapModifier::Super),
        ];
        for (raw, expected) in bare {
            assert_eq!(DoubleTapModifier::parse_modifier_name(raw), Some(expected));
            assert_eq!(
                DoubleTapModifier::parse_canonical(raw),
                None,
                "bare modifier `{raw}` must NOT parse as canonical double-tap"
            );
        }

        // Rejected strings
        for invalid in [
            "",
            "   ",
            "ctrl+alt",
            "ctrl+shift",
            "ctrl+c",
            "alt+space",
            "cmd+space",
            "double",
            "double+",
            "+ctrl",
            "double++ctrl",
            "double+space",
            "double+a",
            "double+ctrl+shift",
            "ctrl+ctrl+ctrl",
            "triple+ctrl",
            "⌃",
            "⌃⌃⌃",
        ] {
            assert_eq!(
                DoubleTapModifier::parse_canonical(invalid),
                None,
                "invalid `{invalid}` must be rejected"
            );
        }
    }
}
