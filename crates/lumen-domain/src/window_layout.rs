//! Cross-platform window layout planner, `WindowSplitRatio` parser, iterative
//! water-filling `distribute_1d` (`INV-71`), and `auto_tile_layout` (`INV-72`).
//!
//! Coordinates are top-left screen points/pixels (`x` grows right, `y` grows down)
//! matching both macOS AX coordinates and Windows Win32 coordinates.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Axis-aligned rectangle in top-left origin coordinates (`x` right, `y` down).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn min_x(self) -> f64 {
        self.x
    }

    pub fn max_x(self) -> f64 {
        self.x + self.width
    }

    pub fn min_y(self) -> f64 {
        self.y
    }

    pub fn max_y(self) -> f64 {
        self.y + self.height
    }

    pub fn mid_x(self) -> f64 {
        self.x + self.width / 2.0
    }

    pub fn mid_y(self) -> f64 {
        self.y + self.height / 2.0
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let left = self.min_x().max(other.min_x());
        let top = self.min_y().max(other.min_y());
        let right = self.max_x().min(other.max_x());
        let bottom = self.max_y().min(other.max_y());
        if right > left && bottom > top {
            Some(Self::new(left, top, right - left, bottom - top))
        } else {
            None
        }
    }

    /// Clamps `self`'s origin so it stays as much inside `bounds` as possible (`INV-71`).
    pub fn clamp_to(self, bounds: Self) -> Self {
        let x = self
            .min_x()
            .max(bounds.min_x())
            .min(bounds.min_x().max(bounds.max_x() - self.width));
        let y = self
            .min_y()
            .max(bounds.min_y())
            .min(bounds.min_y().max(bounds.max_y() - self.height));
        Self::new(x, y, self.width, self.height)
    }
}

/// 2D size in screen points/pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
}

/// Display geometry (full frame and usable work area excluding dock/taskbar/menu bar).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayInfo {
    pub frame: Rect,
    pub visible_frame: Rect,
}

/// Validated multi-pane split ratio (`2..=4` weights, each in `1..=99`, each >= 10% share).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WindowSplitRatio {
    weights: Vec<u32>,
}

impl WindowSplitRatio {
    /// Constructs a validated split ratio (`2..=4` weights, each `1..=99`, `min_weight * 10 >= sum`).
    pub fn new(weights: Vec<u32>) -> Option<Self> {
        if !(2..=4).contains(&weights.len()) {
            return None;
        }
        if !weights.iter().all(|&w| (1..=99).contains(&w)) {
            return None;
        }
        let sum: u32 = weights.iter().sum();
        let min_w = *weights.iter().min()?;
        if min_w.saturating_mul(10) < sum {
            return None;
        }
        Some(Self { weights })
    }

    /// Parses compact digits (`21`, `12`, `73`, `121`), colon-separated (`2:1`, `70:30`, `2：1`),
    /// or space-separated (`2 1`, `1 2 1`) split ratios, optionally prefixed with `win `.
    pub fn parse(raw: &str) -> Option<Self> {
        let mut trimmed = raw.trim();
        if let Some(rest) = strip_win_prefix(trimmed) {
            trimmed = rest.trim();
        }
        if trimmed.is_empty() || trimmed.contains('/') {
            return None;
        }

        // Compact single-digit shorthand: `21`, `12`, `73`, `121`, `1221` (digits 1..=9 only).
        if (2..=4).contains(&trimmed.len()) && trimmed.bytes().all(|b| (b'1'..=b'9').contains(&b)) {
            let weights: Vec<u32> = trimmed.bytes().map(|b| u32::from(b - b'0')).collect();
            return Self::new(weights);
        }

        // Reject empty segments around `:` or fullwidth `：`, e.g. `:2` or `2::1`.
        if trimmed.contains(':') || trimmed.contains('：') {
            for seg in trimmed.split([':', '：']) {
                if seg.trim().is_empty() {
                    return None;
                }
            }
        }

        let parts: Vec<&str> = trimmed
            .split(|c: char| c == ':' || c == '：' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .collect();
        if !(2..=4).contains(&parts.len()) {
            return None;
        }
        let mut weights = Vec::with_capacity(parts.len());
        for part in parts {
            if !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let val: u32 = part.parse().ok()?;
            weights.push(val);
        }
        Self::new(weights)
    }

    pub fn weights(&self) -> &[u32] {
        &self.weights
    }

    pub fn total(&self) -> u32 {
        self.weights.iter().sum()
    }

    pub fn label(&self) -> String {
        self.weights
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(":")
    }

    pub fn reversed(&self) -> Self {
        let mut rev = self.weights.clone();
        rev.reverse();
        Self { weights: rev }
    }

    /// Computes largest-remainder integer percentages summing to exactly 100.
    pub fn percentages(&self) -> Vec<u32> {
        let sum = self.total();
        let mut result: Vec<u32> = self.weights.iter().map(|&w| (w * 100) / sum).collect();
        let deficit = 100u32.saturating_sub(result.iter().sum());
        if deficit > 0 {
            let mut order: Vec<usize> = (0..self.weights.len()).collect();
            order.sort_by(|&lhs, &rhs| {
                let rem_l = (self.weights[lhs] * 100) % sum;
                let rem_r = (self.weights[rhs] * 100) % sum;
                rem_r.cmp(&rem_l).then_with(|| lhs.cmp(&rhs))
            });
            for idx in order.into_iter().take(deficit as usize) {
                result[idx] += 1;
            }
        }
        result
    }
}

fn strip_win_prefix(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.len() >= 4 && bytes[..3].eq_ignore_ascii_case(b"win") && bytes[3].is_ascii_whitespace()
    {
        return Some(&s[4..]);
    }
    None
}

/// Supported window tiling and positioning commands.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum WindowCommand {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopThird,
    MiddleThird,
    BottomThird,
    TopTwoThirds,
    BottomTwoThirds,
    Maximize,
    Center,
    AlmostMaximize,
    ReasonableSize,
    NextDisplay,
    PreviousDisplay,
    Restore,
    AutoTile,
    AutoTileRatio { ratio: WindowSplitRatio },
    Swap,
    Rotate,
    RotateCcw,
}

/// Optional user-configurable global window tiling hotkey actions (`#166`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TilingHotkeyAction {
    LeftHalf,
    RightHalf,
    Maximize,
    Center,
    Swap,
    Rotate,
}

impl TilingHotkeyAction {
    pub const ALL: [TilingHotkeyAction; 6] = [
        Self::LeftHalf,
        Self::RightHalf,
        Self::Maximize,
        Self::Center,
        Self::Swap,
        Self::Rotate,
    ];

    pub const fn to_window_command(self) -> WindowCommand {
        match self {
            Self::LeftHalf => WindowCommand::LeftHalf,
            Self::RightHalf => WindowCommand::RightHalf,
            Self::Maximize => WindowCommand::Maximize,
            Self::Center => WindowCommand::Center,
            Self::Swap => WindowCommand::Swap,
            Self::Rotate => WindowCommand::Rotate,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LeftHalf => "left_half",
            Self::RightHalf => "right_half",
            Self::Maximize => "maximize",
            Self::Center => "center",
            Self::Swap => "swap",
            Self::Rotate => "rotate",
        }
    }
}

/// Parses an explicit `win <arg>` query into a [`WindowCommand`] (e.g., `win 21`, `win 70:30`,
/// `win left`, `win tile`, `win max`, `win swap`, `win rotate`, `win rotate-ccw`).
pub fn parse_window_command(query: &str) -> Option<WindowCommand> {
    let rest = strip_win_prefix(query.trim())?.trim();
    if rest.is_empty() {
        return None;
    }
    if let Some(ratio) = WindowSplitRatio::parse(rest) {
        return Some(WindowCommand::AutoTileRatio { ratio });
    }
    match rest.to_ascii_lowercase().as_str() {
        "left" | "l" | "left-half" => Some(WindowCommand::LeftHalf),
        "right" | "r" | "right-half" => Some(WindowCommand::RightHalf),
        "top" | "t" | "top-half" => Some(WindowCommand::TopHalf),
        "bottom" | "b" | "bottom-half" => Some(WindowCommand::BottomHalf),
        "max" | "maximize" | "full" => Some(WindowCommand::Maximize),
        "center" | "c" => Some(WindowCommand::Center),
        "almost" | "almost-maximize" => Some(WindowCommand::AlmostMaximize),
        "reasonable" | "reasonable-size" => Some(WindowCommand::ReasonableSize),
        "next" | "next-display" => Some(WindowCommand::NextDisplay),
        "prev" | "previous" | "previous-display" => Some(WindowCommand::PreviousDisplay),
        "restore" | "undo" => Some(WindowCommand::Restore),
        "tile" | "auto" | "auto-tile" => Some(WindowCommand::AutoTile),
        "swap" | "flip" | "switch" => Some(WindowCommand::Swap),
        "rotate" | "cycle" | "rot" => Some(WindowCommand::Rotate),
        "rotate-ccw" | "ccw" | "rotate-left" | "cycle-prev" => Some(WindowCommand::RotateCcw),
        "top-third" => Some(WindowCommand::TopThird),
        "middle-third" => Some(WindowCommand::MiddleThird),
        "bottom-third" => Some(WindowCommand::BottomThird),
        "top-two-thirds" => Some(WindowCommand::TopTwoThirds),
        "bottom-two-thirds" => Some(WindowCommand::BottomTwoThirds),
        _ => None,
    }
}

/// Swaps the target slots of the first two tiled windows (`[frames[1], frames[0], ...]`),
/// keeping any remaining slots unchanged. Returns `None` when `frames.len() < 2`.
pub fn swap_frames(frames: &[Rect]) -> Option<Vec<Rect>> {
    if frames.len() < 2 {
        return None;
    }
    let mut out = frames.to_vec();
    out.swap(0, 1);
    Some(out)
}

/// Cyclically rotates `frames` across `[0..n]`:
/// - `clockwise == true`: window `i` moves to slot `(i + 1) % n` (`target[i] = frames[(i + 1) % n]`)
/// - `clockwise == false`: window `i` moves to slot `(i + n - 1) % n` (`target[i] = frames[(i + n - 1) % n]`)
///
/// Returns `None` when `frames.len() < 2`.
pub fn rotate_frames(frames: &[Rect], clockwise: bool) -> Option<Vec<Rect>> {
    let n = frames.len();
    if n < 2 {
        return None;
    }
    let out = (0..n)
        .map(|i| {
            if clockwise {
                frames[(i + 1) % n]
            } else {
                frames[(i + n - 1) % n]
            }
        })
        .collect();
    Some(out)
}

/// Structured multi-window tiling geometry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutoTileLayout {
    Single {
        rect: Rect,
    },
    Columns {
        cells: Vec<Rect>,
    },
    Rows {
        cells: Vec<Rect>,
    },
    MasterStack {
        master: Rect,
        stack: Vec<Rect>,
    },
    Grid {
        columns: usize,
        rows: usize,
        cells: Vec<Rect>,
    },
}

impl AutoTileLayout {
    /// Returns all window slots in deterministic visual order.
    pub fn cells(&self) -> Vec<Rect> {
        match self {
            Self::Single { rect } => vec![*rect],
            Self::Columns { cells } | Self::Rows { cells } | Self::Grid { cells, .. } => {
                cells.clone()
            }
            Self::MasterStack { master, stack } => {
                let mut out = Vec::with_capacity(1 + stack.len());
                out.push(*master);
                out.extend_from_slice(stack);
                out
            }
        }
    }
}

/// Iterative water-filling 1D layout rebalancer upholding `INV-71`.
///
/// - Returns `None` when all windows already fit within `<= 4pt` of their initial slots.
/// - Yields non-overlapping cells summing to `total` (`c >= 1`) whenever
///   `remaining >= flexible.len()`.
/// - In tight-budget regimes (`remaining < flexible.len()`), clamps flexible fallback
///   to `min(min_flexible, max(total, 1.0))` so cells stay `>= 1pt` and within `bounds`.
pub fn distribute_1d(
    total: f64,
    initial: &[f64],
    actual: &[f64],
    min_flexible: f64,
) -> Option<Vec<f64>> {
    if initial.len() != actual.len() || initial.is_empty() || !total.is_finite() || total <= 0.0 {
        return None;
    }

    let mut constrained = HashSet::new();
    for idx in 0..initial.len() {
        if actual[idx] > initial[idx] + 4.0 {
            constrained.insert(idx);
        }
    }
    if constrained.is_empty() {
        return None;
    }

    let mut result = vec![0.0_f64; initial.len()];
    let mut locked_sum = 0.0_f64;
    for &idx in &constrained {
        let clamped = actual[idx].clamp(1.0, total.max(1.0));
        result[idx] = clamped;
        locked_sum += clamped;
    }

    let flexible: Vec<usize> = (0..initial.len())
        .filter(|idx| !constrained.contains(idx))
        .collect();
    if flexible.is_empty() {
        return Some(result);
    }

    let remaining = (total - locked_sum).max(0.0);
    if remaining >= flexible.len() as f64 {
        let floor_min = min_flexible.min((remaining / flexible.len() as f64).floor());
        let mut pool = remaining;
        let mut active = flexible;
        while !active.is_empty() {
            let weight_sum: f64 = active.iter().map(|&idx| initial[idx].max(1.0)).sum();
            let under: Vec<usize> = if active.len() > 1 {
                active
                    .iter()
                    .copied()
                    .filter(|&idx| (pool * initial[idx].max(1.0) / weight_sum).floor() < floor_min)
                    .collect()
            } else {
                Vec::new()
            };
            if !under.is_empty() {
                let clamped: HashSet<usize> = under.iter().copied().collect();
                for idx in under {
                    result[idx] = floor_min;
                    pool -= floor_min;
                }
                active.retain(|idx| !clamped.contains(idx));
            } else {
                let mut allocated = 0.0_f64;
                for &idx in &active[..active.len() - 1] {
                    let share = (pool * initial[idx].max(1.0) / weight_sum).floor();
                    result[idx] = share;
                    allocated += share;
                }
                if let Some(&last) = active.last() {
                    result[last] = (pool - allocated).max(0.0);
                }
                break;
            }
        }
    } else {
        // INV-71 tight-budget fallback: bounded to `min(min_flexible, max(total, 1.0))` and >= 1.0.
        let fallback = min_flexible.min(total.max(1.0)).max(1.0);
        for idx in flexible {
            result[idx] = fallback;
        }
    }

    Some(result)
}

/// Cross-platform multi-display window layout planner upholding `INV-71` and `INV-72`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowLayoutPlanner {
    pub displays: Vec<DisplayInfo>,
}

impl WindowLayoutPlanner {
    pub fn new(displays: Vec<DisplayInfo>) -> Self {
        Self { displays }
    }

    /// Computes a single-window target rect for positioning commands (`LeftHalf`, `Maximize`, etc.).
    pub fn placement(
        &self,
        command: &WindowCommand,
        current: Rect,
        previous: Option<Rect>,
    ) -> Option<Rect> {
        let reference = match command {
            WindowCommand::Restore => {
                let prev = previous?;
                if self.is_covered_by_visible_frames(prev) {
                    return Some(prev);
                }
                prev
            }
            WindowCommand::AutoTile
            | WindowCommand::AutoTileRatio { .. }
            | WindowCommand::Swap
            | WindowCommand::Rotate
            | WindowCommand::RotateCcw => return None,
            _ => current,
        };

        let index = self.display_index(reference)?;
        let visible = self.displays[index].visible_frame;
        let mut bounds = visible;

        let frame = match command {
            WindowCommand::LeftHalf => {
                let w = (visible.width / 2.0).floor();
                Rect::new(visible.x, visible.y, w, visible.height)
            }
            WindowCommand::RightHalf => {
                let split = visible.x + (visible.width / 2.0).floor();
                Rect::new(split, visible.y, visible.max_x() - split, visible.height)
            }
            WindowCommand::TopHalf => {
                let h = (visible.height / 2.0).floor();
                Rect::new(visible.x, visible.y, visible.width, h)
            }
            WindowCommand::BottomHalf => {
                let split = visible.y + (visible.height / 2.0).floor();
                Rect::new(visible.x, split, visible.width, visible.max_y() - split)
            }
            WindowCommand::TopThird
            | WindowCommand::MiddleThird
            | WindowCommand::BottomThird
            | WindowCommand::TopTwoThirds
            | WindowCommand::BottomTwoThirds => {
                let s1 = visible.y + (visible.height / 3.0).floor();
                let s2 = visible.y + (visible.height * 2.0 / 3.0).floor();
                let (top, bottom) = match command {
                    WindowCommand::TopThird => (visible.y, s1),
                    WindowCommand::MiddleThird => (s1, s2),
                    WindowCommand::BottomThird => (s2, visible.max_y()),
                    WindowCommand::TopTwoThirds => (visible.y, s2),
                    _ => (s1, visible.max_y()),
                };
                Rect::new(visible.x, top, visible.width, bottom - top)
            }
            WindowCommand::Maximize => visible,
            WindowCommand::Center => centered(fit(current, visible), visible),
            WindowCommand::AlmostMaximize => centered(
                Size::new(
                    (visible.width * 0.9).floor(),
                    (visible.height * 0.9).floor(),
                ),
                visible,
            ),
            WindowCommand::ReasonableSize => centered(
                Size::new(
                    (visible.width * 2.0 / 3.0).floor(),
                    (visible.height * 2.0 / 3.0).floor(),
                ),
                visible,
            ),
            WindowCommand::NextDisplay | WindowCommand::PreviousDisplay => {
                if self.displays.len() <= 1 {
                    return None;
                }
                let next_idx = if *command == WindowCommand::NextDisplay {
                    (index + 1) % self.displays.len()
                } else {
                    (index + self.displays.len() - 1) % self.displays.len()
                };
                bounds = self.displays[next_idx].visible_frame;
                let size = fit(current, bounds);
                let fx = fraction(current.x - visible.x, visible.width - current.width);
                let fy = fraction(current.y - visible.y, visible.height - current.height);
                Rect::new(
                    bounds.x + (fx * (bounds.width - size.width)).round(),
                    bounds.y + (fy * (bounds.height - size.height)).round(),
                    size.width,
                    size.height,
                )
            }
            WindowCommand::Restore => {
                let size = fit(reference, bounds);
                Rect::new(reference.x, reference.y, size.width, size.height)
            }
            WindowCommand::AutoTile
            | WindowCommand::AutoTileRatio { .. }
            | WindowCommand::Swap
            | WindowCommand::Rotate
            | WindowCommand::RotateCcw => return None,
        };

        Some(frame.clamp_to(bounds))
    }

    /// Computes multi-window auto-tile geometry on `display_index` upholding `INV-72`:
    /// returns `min(window_count, 6)` cells on wide landscape displays (`>= 2000pt`) and
    /// `min(window_count, 4)` on narrower/portrait displays.
    pub fn auto_tile_layout(
        &self,
        window_count: usize,
        display_index: usize,
        ratio: Option<&WindowSplitRatio>,
    ) -> Option<AutoTileLayout> {
        if window_count == 0 || display_index >= self.displays.len() {
            return None;
        }
        let visible = self.displays[display_index].visible_frame;
        if visible.is_empty() {
            return None;
        }
        let is_portrait = visible.height > visible.width;
        let clamp_all = |rects: Vec<Rect>| -> Vec<Rect> {
            rects.into_iter().map(|r| r.clamp_to(visible)).collect()
        };

        if let Some(r) = ratio {
            return self.weighted_auto_tile_layout(
                window_count,
                display_index,
                visible,
                is_portrait,
                r,
            );
        }

        match window_count {
            1 => {
                let rect = if visible.width >= 1700.0 {
                    centered(
                        Size::new(
                            (visible.width * 0.9).floor(),
                            (visible.height * 0.9).floor(),
                        ),
                        visible,
                    )
                } else {
                    visible
                };
                Some(AutoTileLayout::Single {
                    rect: rect.clamp_to(visible),
                })
            }
            2 => {
                if is_portrait {
                    Some(AutoTileLayout::Rows {
                        cells: clamp_all(weighted_rows(&[1, 1], visible)),
                    })
                } else {
                    Some(AutoTileLayout::Columns {
                        cells: clamp_all(weighted_columns(&[1, 1], visible)),
                    })
                }
            }
            3 => {
                if is_portrait {
                    Some(AutoTileLayout::Rows {
                        cells: clamp_all(weighted_rows(&[1, 1, 1], visible)),
                    })
                } else if visible.width >= 2200.0 || visible.width / visible.height.max(1.0) >= 2.0
                {
                    Some(AutoTileLayout::Columns {
                        cells: clamp_all(weighted_columns(&[1, 1, 1], visible)),
                    })
                } else {
                    let split = visible.x + (visible.width * 0.55).floor();
                    let left = Rect::new(visible.x, visible.y, split - visible.x, visible.height);
                    let right =
                        Rect::new(split, visible.y, visible.max_x() - split, visible.height);
                    Some(AutoTileLayout::MasterStack {
                        master: left.clamp_to(visible),
                        stack: clamp_all(weighted_rows(&[1, 1], right)),
                    })
                }
            }
            4 => {
                if is_portrait && visible.width < 1000.0 {
                    Some(AutoTileLayout::Rows {
                        cells: clamp_all(weighted_rows(&[1, 1, 1, 1], visible)),
                    })
                } else {
                    Some(AutoTileLayout::Grid {
                        columns: 2,
                        rows: 2,
                        cells: clamp_all(weighted_grid(&[1, 1], 2, visible)),
                    })
                }
            }
            _ => {
                if visible.width >= 2000.0 && !is_portrait {
                    let cap = window_count.min(6);
                    let mut cells = weighted_grid(&[1, 1, 1], 2, visible);
                    cells.truncate(cap);
                    Some(AutoTileLayout::Grid {
                        columns: 3,
                        rows: 2,
                        cells: clamp_all(cells),
                    })
                } else {
                    self.auto_tile_layout(4, display_index, None)
                }
            }
        }
    }

    fn weighted_auto_tile_layout(
        &self,
        window_count: usize,
        display_index: usize,
        visible: Rect,
        is_portrait: bool,
        ratio: &WindowSplitRatio,
    ) -> Option<AutoTileLayout> {
        let clamp_all = |rects: Vec<Rect>| -> Vec<Rect> {
            rects.into_iter().map(|r| r.clamp_to(visible)).collect()
        };
        let weights = ratio.weights();
        let total = f64::from(ratio.total());

        match window_count {
            1 => {
                let w0 = f64::from(weights[0]);
                let rect = if is_portrait {
                    let h = (visible.height * w0 / total).floor();
                    Rect::new(visible.x, visible.y, visible.width, h)
                } else {
                    let w = (visible.width * w0 / total).floor();
                    Rect::new(visible.x, visible.y, w, visible.height)
                };
                Some(AutoTileLayout::Single {
                    rect: rect.clamp_to(visible),
                })
            }
            2 => {
                let w = &weights[..2];
                if is_portrait {
                    Some(AutoTileLayout::Rows {
                        cells: clamp_all(weighted_rows(w, visible)),
                    })
                } else {
                    Some(AutoTileLayout::Columns {
                        cells: clamp_all(weighted_columns(w, visible)),
                    })
                }
            }
            3 => {
                if weights.len() >= 3 {
                    let w = &weights[..3];
                    if is_portrait {
                        return Some(AutoTileLayout::Rows {
                            cells: clamp_all(weighted_rows(w, visible)),
                        });
                    }
                    return Some(AutoTileLayout::Columns {
                        cells: clamp_all(weighted_columns(w, visible)),
                    });
                }
                if is_portrait {
                    return Some(AutoTileLayout::Rows {
                        cells: clamp_all(weighted_rows(
                            &[weights[0] * 2, weights[1], weights[1]],
                            visible,
                        )),
                    });
                }
                let split = visible.x + (visible.width * f64::from(weights[0]) / total).floor();
                let left = Rect::new(visible.x, visible.y, split - visible.x, visible.height);
                let right = Rect::new(split, visible.y, visible.max_x() - split, visible.height);
                Some(AutoTileLayout::MasterStack {
                    master: left.clamp_to(visible),
                    stack: clamp_all(weighted_rows(&[1, 1], right)),
                })
            }
            _ => {
                // INV-72: 2-weight ratio applies to 4 windows only; >= 5 on wide landscape
                // falls through to default 3x2 grid returning min(window_count, 6) cells!
                if weights.len() == 2 && window_count <= 4 {
                    let (w0, w1) = (weights[0], weights[1]);
                    if is_portrait && visible.width < 1000.0 {
                        return Some(AutoTileLayout::Rows {
                            cells: clamp_all(weighted_rows(&[w0, w0, w1, w1], visible)),
                        });
                    }
                    return Some(AutoTileLayout::Grid {
                        columns: 2,
                        rows: 2,
                        cells: clamp_all(weighted_grid(&[w0, w1], 2, visible)),
                    });
                }
                if weights.len() == 3
                    && window_count >= 5
                    && visible.width >= 2000.0
                    && !is_portrait
                {
                    let mut cells = weighted_grid(&weights[..3], 2, visible);
                    cells.truncate(window_count.min(6));
                    return Some(AutoTileLayout::Grid {
                        columns: 3,
                        rows: 2,
                        cells: clamp_all(cells),
                    });
                }
                self.auto_tile_layout(window_count, display_index, None)
            }
        }
    }

    /// Rebalances window slots when any window enforces a larger minimum size (`INV-71`).
    /// Returns `None` when every window already fits within `<= 4pt` of its planned slot.
    pub fn reflow(
        &self,
        layout: &AutoTileLayout,
        actual_sizes: &[Size],
        bounds: Rect,
    ) -> Option<Vec<Rect>> {
        match layout {
            AutoTileLayout::Single { .. } => None,
            AutoTileLayout::Columns { cells } => {
                if actual_sizes.len() != cells.len() {
                    return None;
                }
                let init: Vec<f64> = cells.iter().map(|c| c.width).collect();
                let act: Vec<f64> = actual_sizes.iter().map(|s| s.width).collect();
                let widths = distribute_1d(bounds.width, &init, &act, 240.0)?;
                let mut x = bounds.x;
                let out = widths
                    .into_iter()
                    .map(|w| {
                        let rect = Rect::new(x, bounds.y, w, bounds.height).clamp_to(bounds);
                        x = (x + w).min(bounds.max_x());
                        rect
                    })
                    .collect();
                Some(out)
            }
            AutoTileLayout::Rows { cells } => {
                if actual_sizes.len() != cells.len() {
                    return None;
                }
                let init: Vec<f64> = cells.iter().map(|c| c.height).collect();
                let act: Vec<f64> = actual_sizes.iter().map(|s| s.height).collect();
                let heights = distribute_1d(bounds.height, &init, &act, 180.0)?;
                let mut y = bounds.y;
                let out = heights
                    .into_iter()
                    .map(|h| {
                        let rect = Rect::new(bounds.x, y, bounds.width, h).clamp_to(bounds);
                        y = (y + h).min(bounds.max_y());
                        rect
                    })
                    .collect();
                Some(out)
            }
            AutoTileLayout::MasterStack { master, stack } => {
                if stack.len() != 2 || actual_sizes.len() != 3 {
                    return None;
                }
                let col_w = distribute_1d(
                    bounds.width,
                    &[master.width, stack[0].width],
                    &[
                        actual_sizes[0].width,
                        actual_sizes[1].width.max(actual_sizes[2].width),
                    ],
                    280.0,
                );
                let row_h = distribute_1d(
                    bounds.height,
                    &[stack[0].height, stack[1].height],
                    &[actual_sizes[1].height, actual_sizes[2].height],
                    180.0,
                );
                if col_w.is_none() && row_h.is_none() {
                    return None;
                }
                let w0 = col_w.as_ref().map_or(master.width, |v| v[0]);
                let w1 = col_w.as_ref().map_or(stack[0].width, |v| v[1]);
                let h1 = row_h.as_ref().map_or(stack[0].height, |v| v[0]);
                let h2 = row_h.as_ref().map_or(stack[1].height, |v| v[1]);
                let right_x = (bounds.x + w0).min(bounds.x.max(bounds.max_x() - w1));
                let bottom_y = (bounds.y + h1).min(bounds.y.max(bounds.max_y() - h2));
                Some(vec![
                    Rect::new(bounds.x, bounds.y, w0, bounds.height).clamp_to(bounds),
                    Rect::new(right_x, bounds.y, w1, h1).clamp_to(bounds),
                    Rect::new(right_x, bottom_y, w1, h2).clamp_to(bounds),
                ])
            }
            AutoTileLayout::Grid {
                columns,
                rows,
                cells,
            } => {
                if *columns == 0
                    || *rows == 0
                    || actual_sizes.is_empty()
                    || actual_sizes.len() > cells.len()
                {
                    return None;
                }
                let init_col_w: Vec<f64> = (0..*columns).map(|c| cells[c].width).collect();
                let act_col_w: Vec<f64> = (0..*columns)
                    .map(|col| {
                        (0..*rows)
                            .filter_map(|row| {
                                let idx = row * *columns + col;
                                actual_sizes.get(idx).map(|s| s.width)
                            })
                            .fold(f64::NEG_INFINITY, f64::max)
                            .max(init_col_w[col])
                    })
                    .collect();
                let init_row_h: Vec<f64> = (0..*rows).map(|r| cells[r * *columns].height).collect();
                let act_row_h: Vec<f64> = (0..*rows)
                    .map(|row| {
                        (0..*columns)
                            .filter_map(|col| {
                                let idx = row * *columns + col;
                                actual_sizes.get(idx).map(|s| s.height)
                            })
                            .fold(f64::NEG_INFINITY, f64::max)
                            .max(init_row_h[row])
                    })
                    .collect();
                let col_w = distribute_1d(bounds.width, &init_col_w, &act_col_w, 240.0);
                let row_h = distribute_1d(bounds.height, &init_row_h, &act_row_h, 180.0);
                if col_w.is_none() && row_h.is_none() {
                    return None;
                }
                let final_w = col_w.unwrap_or(init_col_w);
                let final_h = row_h.unwrap_or(init_row_h);
                let mut result = Vec::with_capacity(actual_sizes.len());
                let mut y = bounds.y;
                for &h in final_h.iter().take(*rows) {
                    let mut x = bounds.x;
                    for &w in final_w.iter().take(*columns) {
                        if result.len() == actual_sizes.len() {
                            return Some(result);
                        }
                        result.push(Rect::new(x, y, w, h).clamp_to(bounds));
                        x = (x + w).min(bounds.max_x());
                    }
                    y = (y + h).min(bounds.max_y());
                }
                Some(result)
            }
        }
    }

    pub fn display_index(&self, rect: Rect) -> Option<usize> {
        self.displays
            .iter()
            .enumerate()
            .min_by(|(lhs_i, lhs), (rhs_i, rhs)| {
                let rank = |idx: usize, screen: Rect| -> (f64, f64, usize) {
                    let area = screen
                        .intersection(rect)
                        .map_or(0.0, |i| i.width * i.height);
                    let dx = (screen.min_x() - rect.mid_x())
                        .max(rect.mid_x() - screen.max_x())
                        .max(0.0);
                    let dy = (screen.min_y() - rect.mid_y())
                        .max(rect.mid_y() - screen.max_y())
                        .max(0.0);
                    (-area, dx * dx + dy * dy, idx)
                };
                let a = rank(*lhs_i, lhs.frame);
                let b = rank(*rhs_i, rhs.frame);
                a.0.total_cmp(&b.0)
                    .then_with(|| a.1.total_cmp(&b.1))
                    .then_with(|| a.2.cmp(&b.2))
            })
            .map(|(idx, _)| idx)
    }

    fn is_covered_by_visible_frames(&self, frame: Rect) -> bool {
        if frame.is_empty() {
            return false;
        }
        let mut intersections: Vec<Rect> = self
            .displays
            .iter()
            .filter_map(|d| d.visible_frame.intersection(frame))
            .collect();
        intersections.sort_by(|a, b| a.min_y().total_cmp(&b.min_y()));
        let mut edges = vec![frame.min_x(), frame.max_x()];
        for r in &intersections {
            edges.push(r.min_x());
            edges.push(r.max_x());
        }
        edges.sort_by(f64::total_cmp);
        for win in edges.windows(2) {
            let (left, right) = (win[0], win[1]);
            if left >= right {
                continue;
            }
            let mut covered_y = frame.min_y();
            for rect in &intersections {
                if rect.min_x() <= left && rect.max_x() >= right {
                    if rect.min_y() > covered_y {
                        break;
                    }
                    covered_y = covered_y.max(rect.max_y());
                    if covered_y >= frame.max_y() {
                        break;
                    }
                }
            }
            if covered_y < frame.max_y() {
                return false;
            }
        }
        true
    }
}

/// Slices `rect` horizontally by integer `weights`; the last slice absorbs rounding remainder.
pub fn weighted_columns(weights: &[u32], rect: Rect) -> Vec<Rect> {
    let total: u32 = weights.iter().sum();
    if weights.is_empty() || total == 0 {
        return Vec::new();
    }
    let total_f = f64::from(total);
    let mut prefix = 0u32;
    weights
        .iter()
        .enumerate()
        .map(|(idx, &w)| {
            let prev = prefix;
            prefix += w;
            let min_x = if idx == 0 {
                rect.min_x()
            } else {
                rect.min_x() + (rect.width * f64::from(prev) / total_f).floor()
            };
            let max_x = if idx + 1 == weights.len() {
                rect.max_x()
            } else {
                rect.min_x() + (rect.width * f64::from(prefix) / total_f).floor()
            };
            Rect::new(min_x, rect.y, (max_x - min_x).max(1.0), rect.height)
        })
        .collect()
}

/// Slices `rect` vertically (top-to-bottom) by integer `weights`; the last slice absorbs remainder.
pub fn weighted_rows(weights: &[u32], rect: Rect) -> Vec<Rect> {
    let total: u32 = weights.iter().sum();
    if weights.is_empty() || total == 0 {
        return Vec::new();
    }
    let total_f = f64::from(total);
    let mut prefix = 0u32;
    weights
        .iter()
        .enumerate()
        .map(|(idx, &w)| {
            let prev = prefix;
            prefix += w;
            let min_y = if idx == 0 {
                rect.min_y()
            } else {
                rect.min_y() + (rect.height * f64::from(prev) / total_f).floor()
            };
            let max_y = if idx + 1 == weights.len() {
                rect.max_y()
            } else {
                rect.min_y() + (rect.height * f64::from(prefix) / total_f).floor()
            };
            Rect::new(rect.x, min_y, rect.width, (max_y - min_y).max(1.0))
        })
        .collect()
}

/// Slices `rect` into `rows` equal horizontal bands, each divided by `column_weights`.
pub fn weighted_grid(column_weights: &[u32], rows: usize, rect: Rect) -> Vec<Rect> {
    let row_weights = vec![1u32; rows];
    weighted_rows(&row_weights, rect)
        .into_iter()
        .flat_map(|band| weighted_columns(column_weights, band))
        .collect()
}

fn fit(rect: Rect, bounds: Rect) -> Size {
    Size::new(rect.width.min(bounds.width), rect.height.min(bounds.height))
}

fn centered(size: Size, bounds: Rect) -> Rect {
    Rect::new(
        (bounds.mid_x() - size.width / 2.0).round(),
        (bounds.mid_y() - size.height / 2.0).round(),
        size.width,
        size.height,
    )
}

fn fraction(offset: f64, travel: f64) -> f64 {
    if travel > 0.0 {
        (offset / travel).clamp(0.0, 1.0)
    } else {
        0.5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_window_command_handles_swap_and_rotate_aliases() {
        for alias in ["win swap", "win flip", "WIN SWITCH", "  win   swap  "] {
            assert_eq!(parse_window_command(alias), Some(WindowCommand::Swap));
        }
        for alias in ["win rotate", "win cycle", "win rot", "WIN ROTATE"] {
            assert_eq!(parse_window_command(alias), Some(WindowCommand::Rotate));
        }
        for alias in [
            "win rotate-ccw",
            "win ccw",
            "win rotate-left",
            "win cycle-prev",
            "WIN CCW",
        ] {
            assert_eq!(parse_window_command(alias), Some(WindowCommand::RotateCcw));
        }
    }

    #[test]
    fn swap_frames_swaps_first_two_slots_and_preserves_split_ratios_and_tail() {
        let r0 = Rect::new(0.0, 0.0, 1120.0, 900.0);
        let r1 = Rect::new(1120.0, 0.0, 480.0, 900.0);
        let r2 = Rect::new(0.0, 900.0, 800.0, 300.0);
        let r3 = Rect::new(800.0, 900.0, 800.0, 300.0);

        assert_eq!(swap_frames(&[]), None);
        assert_eq!(swap_frames(&[r0]), None);
        assert_eq!(swap_frames(&[r0, r1]), Some(vec![r1, r0]));
        assert_eq!(swap_frames(&[r0, r1, r2]), Some(vec![r1, r0, r2]));
        assert_eq!(swap_frames(&[r0, r1, r2, r3]), Some(vec![r1, r0, r2, r3]));

        // Involution: swapping twice restores original slots.
        let once = swap_frames(&[r0, r1, r2]).unwrap();
        assert_eq!(swap_frames(&once), Some(vec![r0, r1, r2]));
    }

    #[test]
    fn rotate_frames_cycles_2_3_4_windows_and_round_trips_cw_ccw() {
        let r0 = Rect::new(0.0, 0.0, 800.0, 500.0);
        let r1 = Rect::new(800.0, 0.0, 800.0, 500.0);
        let r2 = Rect::new(800.0, 500.0, 800.0, 500.0);
        let r3 = Rect::new(0.0, 500.0, 800.0, 500.0);

        assert_eq!(rotate_frames(&[], true), None);
        assert_eq!(rotate_frames(&[r0], false), None);

        // 2 windows: cw and ccw both swap slots, and 2 rotations restore identity.
        let two = vec![r0, r1];
        assert_eq!(rotate_frames(&two, true), Some(vec![r1, r0]));
        assert_eq!(rotate_frames(&two, false), Some(vec![r1, r0]));
        let two_cw = rotate_frames(&two, true).unwrap();
        assert_eq!(rotate_frames(&two_cw, false), Some(two.clone()));
        assert_eq!(rotate_frames(&two_cw, true), Some(two));

        // 3 windows: check exact slot permutation + cw/ccw inverse + 3x cycle identity.
        let three = vec![r0, r1, r2];
        let three_cw = rotate_frames(&three, true).unwrap();
        assert_eq!(three_cw, vec![r1, r2, r0]);
        let three_ccw = rotate_frames(&three, false).unwrap();
        assert_eq!(three_ccw, vec![r2, r0, r1]);
        assert_eq!(rotate_frames(&three_cw, false), Some(three.clone()));
        assert_eq!(rotate_frames(&three_ccw, true), Some(three.clone()));
        let three_cw2 = rotate_frames(&three_cw, true).unwrap();
        assert_eq!(rotate_frames(&three_cw2, true), Some(three));

        // 4 windows: check exact slot permutation + cw/ccw inverse + 4x cycle identity.
        let four = vec![r0, r1, r2, r3];
        let four_cw = rotate_frames(&four, true).unwrap();
        assert_eq!(four_cw, vec![r1, r2, r3, r0]);
        let four_ccw = rotate_frames(&four, false).unwrap();
        assert_eq!(four_ccw, vec![r3, r0, r1, r2]);
        assert_eq!(rotate_frames(&four_cw, false), Some(four.clone()));
        assert_eq!(rotate_frames(&four_ccw, true), Some(four.clone()));

        let mut cur = four.clone();
        for _ in 0..4 {
            cur = rotate_frames(&cur, true).unwrap();
        }
        assert_eq!(cur, four);
    }

    #[test]
    fn tiling_hotkey_action_all_serde_and_command_mapping() {
        assert_eq!(TilingHotkeyAction::ALL.len(), 6);
        let expected = [
            (
                TilingHotkeyAction::LeftHalf,
                "left_half",
                WindowCommand::LeftHalf,
            ),
            (
                TilingHotkeyAction::RightHalf,
                "right_half",
                WindowCommand::RightHalf,
            ),
            (
                TilingHotkeyAction::Maximize,
                "maximize",
                WindowCommand::Maximize,
            ),
            (TilingHotkeyAction::Center, "center", WindowCommand::Center),
            (TilingHotkeyAction::Swap, "swap", WindowCommand::Swap),
            (TilingHotkeyAction::Rotate, "rotate", WindowCommand::Rotate),
        ];

        for (idx, (action, slug, cmd)) in expected.into_iter().enumerate() {
            assert_eq!(TilingHotkeyAction::ALL[idx], action);
            assert_eq!(action.as_str(), slug);
            assert_eq!(action.to_window_command(), cmd);
            let json = serde_json::to_string(&action).unwrap();
            assert_eq!(json, format!("\"{slug}\""));
            let roundtrip: TilingHotkeyAction = serde_json::from_str(&json).unwrap();
            assert_eq!(roundtrip, action);
        }
    }
}
