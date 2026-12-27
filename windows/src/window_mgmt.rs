//! Native window management, split-ratio parsing, layout planning, and Win32 execution.

#[cfg(any(windows, test))]
use anyhow::Context;
use anyhow::{Result, bail};
#[cfg(any(windows, test))]
use std::collections::HashMap;
#[cfg(test)]
use std::collections::HashSet;

/// Minimum width (in physical pixels) enforced for flexible panes during reflow.
pub const DEFAULT_MIN_WIDTH: i32 = 360;
/// Minimum height (in physical pixels) enforced for flexible panes during row reflow.
pub const DEFAULT_MIN_HEIGHT: i32 = 180;
/// Default pixel gap between auto-tiled windows inside the monitor work area.
pub const DEFAULT_GAP_PX: i32 = 8;

#[cfg(any(windows, test))]
const HISTORY_CAPACITY: usize = 32;

/// Validated multi-pane split ratio backed by [`lumen_domain::window_layout::WindowSplitRatio`].
///
/// Normalizes fullwidth colons (`'：'`) before delegating to avoid UTF-8 slice boundaries
/// on multi-byte characters in `strip_win_prefix`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WindowSplitRatio(lumen_domain::window_layout::WindowSplitRatio);

impl WindowSplitRatio {
    pub fn new(weights: Vec<u32>) -> Option<Self> {
        lumen_domain::window_layout::WindowSplitRatio::new(weights).map(Self)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.replace('：', ":");
        lumen_domain::window_layout::WindowSplitRatio::parse(&normalized).map(Self)
    }

    pub fn weights(&self) -> &[u32] {
        self.0.weights()
    }

    pub fn total(&self) -> u32 {
        self.0.total()
    }

    pub fn label(&self) -> String {
        self.0.label()
    }

    pub fn percentages(&self) -> Vec<u32> {
        self.0.percentages()
    }

    pub fn reversed(&self) -> Self {
        Self(self.0.reversed())
    }
}

/// Supported window placement and tiling commands.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WindowCommand {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    Maximize,
    Center,
    AlmostMaximize,
    NextDisplay,
    PreviousDisplay,
    Restore,
    AutoTile,
    AutoTileRatio(WindowSplitRatio),
    Swap,
    Rotate,
    RotateCcw,
    TopThird,
    MiddleThird,
    BottomThird,
    TopTwoThirds,
    BottomTwoThirds,
}

impl WindowCommand {
    /// Returns the stable command identifier (`"window:<slug>"`).
    pub fn id(&self) -> String {
        match self {
            Self::LeftHalf => "window:left-half".to_string(),
            Self::RightHalf => "window:right-half".to_string(),
            Self::TopHalf => "window:top-half".to_string(),
            Self::BottomHalf => "window:bottom-half".to_string(),
            Self::Maximize => "window:maximize".to_string(),
            Self::Center => "window:center".to_string(),
            Self::AlmostMaximize => "window:almost-maximize".to_string(),
            Self::NextDisplay => "window:next-display".to_string(),
            Self::PreviousDisplay => "window:previous-display".to_string(),
            Self::Restore => "window:restore".to_string(),
            Self::AutoTile => "window:auto-tile".to_string(),
            Self::AutoTileRatio(ratio) => {
                let suffix = ratio
                    .weights()
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join("-");
                format!("window:auto-tile-{suffix}")
            }
            Self::Swap => "window:swap".to_string(),
            Self::Rotate => "window:rotate".to_string(),
            Self::RotateCcw => "window:rotate-ccw".to_string(),
            Self::TopThird => "window:top-third".to_string(),
            Self::MiddleThird => "window:middle-third".to_string(),
            Self::BottomThird => "window:bottom-third".to_string(),
            Self::TopTwoThirds => "window:top-two-thirds".to_string(),
            Self::BottomTwoThirds => "window:bottom-two-thirds".to_string(),
        }
    }

    /// Returns the localized display title for `self`.
    pub fn title(&self, is_zh: bool) -> String {
        match self {
            Self::LeftHalf => localize(is_zh, "左半屏", "Left Half"),
            Self::RightHalf => localize(is_zh, "右半屏", "Right Half"),
            Self::TopHalf => localize(is_zh, "上半屏", "Top Half"),
            Self::BottomHalf => localize(is_zh, "下半屏", "Bottom Half"),
            Self::Maximize => localize(is_zh, "最大化", "Maximize"),
            Self::Center => localize(is_zh, "居中", "Center"),
            Self::AlmostMaximize => localize(is_zh, "接近最大化", "Almost Maximize"),
            Self::NextDisplay => localize(is_zh, "移至下一屏幕", "Next Display"),
            Self::PreviousDisplay => localize(is_zh, "移至上一屏幕", "Previous Display"),
            Self::Restore => localize(is_zh, "恢复原窗口大小", "Restore Previous Frame"),
            Self::AutoTile => localize(is_zh, "智能自动分屏", "Auto-Tile Windows"),
            Self::AutoTileRatio(ratio) => {
                let pcts = ratio.percentages();
                if pcts.len() == 2 {
                    if is_zh {
                        format!(
                            "智能分屏 {}（左 {}% · 右 {}%）",
                            ratio.label(),
                            pcts[0],
                            pcts[1]
                        )
                    } else {
                        format!(
                            "Auto-Tile {} (Left {}% · Right {}%)",
                            ratio.label(),
                            pcts[0],
                            pcts[1]
                        )
                    }
                } else {
                    let joined = pcts
                        .iter()
                        .map(|p| format!("{p}%"))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    if is_zh {
                        format!("智能分屏 {}（{}）", ratio.label(), joined)
                    } else {
                        format!("Auto-Tile {} ({})", ratio.label(), joined)
                    }
                }
            }
            Self::Swap => localize(is_zh, "互换两个窗口", "Swap Two Windows"),
            Self::Rotate => localize(is_zh, "顺时针轮换窗口", "Rotate Windows Clockwise"),
            Self::RotateCcw => {
                localize(is_zh, "逆时针轮换窗口", "Rotate Windows Counter-Clockwise")
            }
            Self::TopThird => localize(is_zh, "上三分之一", "Top Third"),
            Self::MiddleThird => localize(is_zh, "中间三分之一", "Middle Third"),
            Self::BottomThird => localize(is_zh, "下三分之一", "Bottom Third"),
            Self::TopTwoThirds => localize(is_zh, "上三分之二", "Top Two Thirds"),
            Self::BottomTwoThirds => localize(is_zh, "下三分之二", "Bottom Two Thirds"),
        }
    }

    /// Returns the localized descriptive subtitle for `self`.
    pub fn subtitle(&self, is_zh: bool) -> String {
        match self {
            Self::LeftHalf => localize(
                is_zh,
                "将当前窗口贴靠到左半屏",
                "Snap active window to left half",
            ),
            Self::RightHalf => localize(
                is_zh,
                "将当前窗口贴靠到右半屏",
                "Snap active window to right half",
            ),
            Self::TopHalf => localize(
                is_zh,
                "将当前窗口贴靠到上半屏",
                "Snap active window to top half",
            ),
            Self::BottomHalf => localize(
                is_zh,
                "将当前窗口贴靠到下半屏",
                "Snap active window to bottom half",
            ),
            Self::Maximize => localize(
                is_zh,
                "填满当前显示器工作区",
                "Fill current monitor work area",
            ),
            Self::Center => localize(
                is_zh,
                "保持尺寸并将窗口居中",
                "Center active window on display",
            ),
            Self::AlmostMaximize => localize(
                is_zh,
                "调整为工作区 90% 大小并居中",
                "Resize to 90% of work area and center",
            ),
            Self::NextDisplay => localize(
                is_zh,
                "将窗口移动到下一个显示器",
                "Move active window to next monitor",
            ),
            Self::PreviousDisplay => localize(
                is_zh,
                "将窗口移动到上一个显示器",
                "Move active window to previous monitor",
            ),
            Self::Restore => localize(
                is_zh,
                "撤销上一次窗口调整或自动分屏",
                "Undo last window placement or auto-tile",
            ),
            Self::AutoTile => localize(
                is_zh,
                "自动平铺当前显示器上的所有可见窗口",
                "Tile visible windows cleanly on active monitor",
            ),
            Self::AutoTileRatio(ratio) => {
                if is_zh {
                    format!("按 {} 比例自动分屏当前显示器窗口", ratio.label())
                } else {
                    format!(
                        "Tile windows on active monitor using {} ratio",
                        ratio.label()
                    )
                }
            }
            Self::Swap => localize(
                is_zh,
                "保持当前分屏比例，互换前两个窗口位置。",
                "Swap the positions of the two primary tiled windows while keeping the split ratio.",
            ),
            Self::Rotate => localize(
                is_zh,
                "将 2–4 个平铺窗口按顺时针循环轮换位置。",
                "Cyclically rotate 2–4 tiled windows clockwise across their slots.",
            ),
            Self::RotateCcw => localize(
                is_zh,
                "将 2–4 个平铺窗口按逆时针循环轮换位置。",
                "Cyclically rotate 2–4 tiled windows counter-clockwise across their slots.",
            ),
            Self::TopThird => localize(is_zh, "贴靠到屏幕上方三分之一", "Snap window to top third"),
            Self::MiddleThird => localize(
                is_zh,
                "贴靠到屏幕中间三分之一",
                "Snap window to middle third",
            ),
            Self::BottomThird => localize(
                is_zh,
                "贴靠到屏幕下方三分之一",
                "Snap window to bottom third",
            ),
            Self::TopTwoThirds => localize(
                is_zh,
                "贴靠到屏幕上方三分之二",
                "Snap window to top two thirds",
            ),
            Self::BottomTwoThirds => localize(
                is_zh,
                "贴靠到屏幕下方三分之二",
                "Snap window to bottom two thirds",
            ),
        }
    }
}

fn localize(is_zh: bool, zh: &str, en: &str) -> String {
    if is_zh {
        zh.to_string()
    } else {
        en.to_string()
    }
}

/// Ranked window command search result produced by [`parse_window_query`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowCommandMatch {
    pub command: WindowCommand,
    pub title: String,
    pub subtitle: String,
    pub score: i32,
}

fn fixed_command_specs() -> Vec<(WindowCommand, &'static [&'static str])> {
    vec![
        (
            WindowCommand::AutoTile,
            &[
                "auto tile",
                "autotile",
                "tile",
                "arrange",
                "layout",
                "自动分屏",
                "自动平铺",
                "平铺",
                "整理窗口",
                "fenping",
                "zidongfenping",
            ],
        ),
        (
            WindowCommand::Swap,
            &[
                "swap",
                "flip",
                "switch",
                "swap windows",
                "互换",
                "交换",
                "互换双窗",
                "互换两个窗口",
                "huhuan",
            ],
        ),
        (
            WindowCommand::Rotate,
            &[
                "rotate",
                "cycle",
                "rot",
                "rotate clockwise",
                "轮换",
                "顺时针轮换",
                "轮换窗口",
                "循环轮换",
                "lunhuan",
            ],
        ),
        (
            WindowCommand::RotateCcw,
            &[
                "rotate-ccw",
                "rotate ccw",
                "ccw",
                "rotate-left",
                "cycle-prev",
                "counter-clockwise",
                "逆时针轮换",
                "逆时针",
                "反向轮换",
            ],
        ),
        (
            WindowCommand::LeftHalf,
            &["left", "left half", "tile left", "l", "左", "左半屏", "zuo"],
        ),
        (
            WindowCommand::RightHalf,
            &[
                "right",
                "right half",
                "tile right",
                "r",
                "右",
                "右半屏",
                "you",
            ],
        ),
        (
            WindowCommand::TopHalf,
            &["top", "top half", "tile top", "up", "上", "上半屏", "shang"],
        ),
        (
            WindowCommand::BottomHalf,
            &[
                "bottom",
                "bottom half",
                "tile bottom",
                "down",
                "下",
                "下半屏",
                "xia",
            ],
        ),
        (
            WindowCommand::Maximize,
            &["max", "maximize", "full", "最大化", "全屏", "zuidahua"],
        ),
        (
            WindowCommand::Center,
            &["center", "centre", "mid", "居中", "窗口居中", "juzhong"],
        ),
        (
            WindowCommand::AlmostMaximize,
            &[
                "almost",
                "almost maximize",
                "almost max",
                "90",
                "接近最大化",
                "大窗口",
            ],
        ),
        (
            WindowCommand::Restore,
            &[
                "restore",
                "undo",
                "reset",
                "back",
                "恢复",
                "恢复原窗口大小",
                "撤销",
                "huifu",
            ],
        ),
        (
            WindowCommand::NextDisplay,
            &[
                "next",
                "next display",
                "next screen",
                "next monitor",
                "下一屏",
                "下个屏幕",
                "xiayiping",
            ],
        ),
        (
            WindowCommand::PreviousDisplay,
            &[
                "prev",
                "previous",
                "prev display",
                "previous display",
                "previous screen",
                "上一屏",
                "上个屏幕",
                "shangyiping",
            ],
        ),
        (
            WindowCommand::TopThird,
            &[
                "top third",
                "top 1/3",
                "1/3 top",
                "上三分之一",
                "上三分一",
                "上1/3",
            ],
        ),
        (
            WindowCommand::MiddleThird,
            &[
                "middle third",
                "mid third",
                "center third",
                "中间三分之一",
                "中三分一",
                "中1/3",
            ],
        ),
        (
            WindowCommand::BottomThird,
            &[
                "bottom third",
                "bottom 1/3",
                "下三分之一",
                "下三分一",
                "下1/3",
            ],
        ),
        (
            WindowCommand::TopTwoThirds,
            &[
                "top two thirds",
                "top 2/3",
                "two thirds top",
                "上三分之二",
                "上三分二",
                "上2/3",
            ],
        ),
        (
            WindowCommand::BottomTwoThirds,
            &[
                "bottom two thirds",
                "bottom 2/3",
                "two thirds bottom",
                "下三分之二",
                "下三分二",
                "下2/3",
            ],
        ),
    ]
}

fn extract_window_term(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    for prefix in ["win", "分屏", "窗口"] {
        if let Some(rest) = strip_prefix_ignore_ascii_case(trimmed, prefix) {
            if rest.is_empty() {
                return Some("");
            }
            if let Some(after_sep) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('：')) {
                return Some(after_sep.trim());
            }
            if rest.starts_with(char::is_whitespace) {
                return Some(rest.trim());
            }
        }
    }
    None
}

fn strip_prefix_ignore_ascii_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_ascii() {
        let head = input.get(..prefix.len())?;
        if head.eq_ignore_ascii_case(prefix) {
            Some(&input[prefix.len()..])
        } else {
            None
        }
    } else {
        input.strip_prefix(prefix)
    }
}

/// Parses window-management launcher queries (`win`, `win 21`, `win 70:30`, `win left`, `分屏`).
pub fn parse_window_query(raw: &str, is_zh: bool) -> Vec<WindowCommandMatch> {
    let Some(term) = extract_window_term(raw) else {
        return Vec::new();
    };

    if term.is_empty() {
        return fixed_command_specs()
            .into_iter()
            .enumerate()
            .map(|(idx, (command, _))| WindowCommandMatch {
                title: command.title(is_zh),
                subtitle: command.subtitle(is_zh),
                command,
                score: 100 - idx as i32,
            })
            .collect();
    }

    if let Some(ratio) = WindowSplitRatio::parse(term) {
        let mut out = Vec::with_capacity(2);
        let primary = WindowCommand::AutoTileRatio(ratio.clone());
        out.push(WindowCommandMatch {
            title: primary.title(is_zh),
            subtitle: primary.subtitle(is_zh),
            command: primary,
            score: 110,
        });
        let reversed = ratio.reversed();
        if reversed != ratio {
            let rev_cmd = WindowCommand::AutoTileRatio(reversed.clone());
            let title = if is_zh {
                let pcts = reversed.percentages();
                if pcts.len() == 2 {
                    format!(
                        "反转分屏 {}（左 {}% · 右 {}%）",
                        reversed.label(),
                        pcts[0],
                        pcts[1]
                    )
                } else {
                    rev_cmd.title(true)
                }
            } else {
                let pcts = reversed.percentages();
                if pcts.len() == 2 {
                    format!(
                        "Reverse Tile {} (Left {}% · Right {}%)",
                        reversed.label(),
                        pcts[0],
                        pcts[1]
                    )
                } else {
                    rev_cmd.title(false)
                }
            };
            out.push(WindowCommandMatch {
                title,
                subtitle: rev_cmd.subtitle(is_zh),
                command: rev_cmd,
                score: 105,
            });
        }
        return out;
    }

    let lower_term = term.to_lowercase();
    let tokens: Vec<&str> = lower_term.split_whitespace().collect();
    let mut matches = Vec::new();

    for (idx, (command, aliases)) in fixed_command_specs().into_iter().enumerate() {
        let title_en = command.title(false);
        let title_zh = command.title(true);
        let mut haystack = Vec::with_capacity(aliases.len() + 3);
        haystack.push(title_en.to_lowercase());
        haystack.push(title_zh.to_lowercase());
        haystack.push(command.id());
        for alias in aliases {
            haystack.push((*alias).to_string());
        }

        let Some(base_score) = score_window_tokens(&lower_term, &tokens, &haystack) else {
            continue;
        };
        matches.push((
            idx,
            WindowCommandMatch {
                title: command.title(is_zh),
                subtitle: command.subtitle(is_zh),
                command,
                score: base_score,
            },
        ));
    }

    matches.sort_by(|a, b| b.1.score.cmp(&a.1.score).then_with(|| a.0.cmp(&b.0)));
    matches.into_iter().map(|(_, m)| m).collect()
}

fn score_window_tokens(lower_term: &str, tokens: &[&str], haystack: &[String]) -> Option<i32> {
    if tokens.len() <= 1 {
        let mut best: Option<i32> = None;
        for cand in haystack {
            let s = if cand == lower_term {
                100
            } else if cand.starts_with(lower_term) {
                90
            } else if cand
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w == lower_term)
            {
                85
            } else if cand
                .split(|c: char| !c.is_alphanumeric())
                .any(|w| w.starts_with(lower_term))
            {
                80
            } else if cand.contains(lower_term) {
                70
            } else {
                continue;
            };
            best = Some(best.map_or(s, |prev| prev.max(s)));
        }
        return best;
    }

    let mut total = 0i32;
    for tok in tokens {
        let tok_score = score_window_tokens(tok, &[*tok], haystack)?;
        total += tok_score;
    }
    Some(total / tokens.len() as i32)
}

/// Top-left pixel rectangle in virtual desktop screen coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn from_xywh(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x.saturating_add(width),
            bottom: y.saturating_add(height),
        }
    }

    pub const fn width(&self) -> i32 {
        let diff = self.right.saturating_sub(self.left);
        if diff > 0 { diff } else { 0 }
    }

    pub const fn height(&self) -> i32 {
        let diff = self.bottom.saturating_sub(self.top);
        if diff > 0 { diff } else { 0 }
    }

    pub const fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }

    pub const fn center_x(&self) -> i32 {
        self.left + self.width() / 2
    }

    pub const fn center_y(&self) -> i32 {
        self.top + self.height() / 2
    }

    pub fn area(&self) -> i64 {
        i64::from(self.width()) * i64::from(self.height())
    }

    pub fn intersection(&self, other: &Self) -> Self {
        let left = self.left.max(other.left);
        let top = self.top.max(other.top);
        let right = self.right.min(other.right);
        let bottom = self.bottom.min(other.bottom);
        if right <= left || bottom <= top {
            Self::new(left, top, left, top)
        } else {
            Self::new(left, top, right, bottom)
        }
    }

    pub fn clamp_to(&self, bounds: &Self) -> Self {
        let max_w = bounds.width();
        let max_h = bounds.height();
        let w = self.width().min(max_w);
        let h = self.height().min(max_h);
        let left = self.left.clamp(bounds.left, bounds.right - w);
        let top = self.top.clamp(bounds.top, bounds.bottom - h);
        Self::from_xywh(left, top, w, h)
    }

    pub fn inset(&self, pad: i32) -> Self {
        let max_px = (self.width() / 2).min(self.height() / 2);
        let p = pad.clamp(0, max_px);
        Self::new(self.left + p, self.top + p, self.right - p, self.bottom - p)
    }
}

/// Monitor geometry used by [`WindowLayoutPlanner`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayWorkArea {
    pub monitor: RectPx,
    pub work_area: RectPx,
    pub is_primary: bool,
}

/// High-level auto-tile geometry family used for pass-2 reflow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoTileLayout {
    Single(RectPx),
    Columns(Vec<RectPx>),
    Rows(Vec<RectPx>),
    MasterStack {
        master: RectPx,
        stack: Vec<RectPx>,
    },
    Grid {
        columns: usize,
        rows: usize,
        cells: Vec<RectPx>,
    },
}

impl AutoTileLayout {
    /// Returns all cell rectangles in placement order.
    pub fn cells(&self) -> Vec<RectPx> {
        match self {
            Self::Single(rect) => vec![*rect],
            Self::Columns(rects) | Self::Rows(rects) => rects.clone(),
            Self::MasterStack { master, stack } => {
                let mut out = Vec::with_capacity(1 + stack.len());
                out.push(*master);
                out.extend_from_slice(stack);
                out
            }
            Self::Grid { cells, .. } => cells.clone(),
        }
    }
}

/// Pure pixel-coordinate planner for single-window commands, multi-window tiling, and reflow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowLayoutPlanner {
    displays: Vec<DisplayWorkArea>,
    gap_px: i32,
}

impl WindowLayoutPlanner {
    pub fn new(displays: Vec<DisplayWorkArea>) -> Self {
        Self::with_gap(displays, DEFAULT_GAP_PX)
    }

    pub fn with_gap(displays: Vec<DisplayWorkArea>, gap_px: i32) -> Self {
        Self {
            displays,
            gap_px: gap_px.max(0),
        }
    }

    pub fn displays(&self) -> &[DisplayWorkArea] {
        &self.displays
    }

    pub fn gap_px(&self) -> i32 {
        self.gap_px
    }

    /// Selects the display index with greatest overlap, falling back to nearest center distance.
    pub fn display_index_for(&self, rect: &RectPx) -> Option<usize> {
        self.displays
            .iter()
            .enumerate()
            .min_by(|(lhs_i, lhs), (rhs_i, rhs)| {
                let key = |idx: usize, d: &DisplayWorkArea| -> (i64, i64, usize) {
                    let area = d.monitor.intersection(rect).area();
                    let cx = rect.center_x();
                    let cy = rect.center_y();
                    let dx = i64::from((d.monitor.left - cx).max(cx - d.monitor.right).max(0));
                    let dy = i64::from((d.monitor.top - cy).max(cy - d.monitor.bottom).max(0));
                    (-area, dx * dx + dy * dy, idx)
                };
                key(*lhs_i, lhs).cmp(&key(*rhs_i, rhs))
            })
            .map(|(idx, _)| idx)
    }

    /// Computes exact target bounds for a single-window [`WindowCommand`].
    pub fn placement(
        &self,
        command: &WindowCommand,
        current: &RectPx,
        previous: Option<&RectPx>,
    ) -> Option<RectPx> {
        if matches!(
            command,
            WindowCommand::AutoTile
                | WindowCommand::AutoTileRatio(_)
                | WindowCommand::Swap
                | WindowCommand::Rotate
                | WindowCommand::RotateCcw
        ) {
            return None;
        }
        if *command == WindowCommand::Restore {
            let prev = previous?;
            if prev.is_empty() {
                return None;
            }
            if self.is_covered_by_work_areas(prev) {
                return Some(*prev);
            }
            let idx = self.display_index_for(prev)?;
            let work = self.displays[idx].work_area;
            let fitted = RectPx::from_xywh(
                prev.left,
                prev.top,
                prev.width().min(work.width()),
                prev.height().min(work.height()),
            );
            return Some(fitted.clamp_to(&work));
        }

        let idx = self.display_index_for(current)?;
        let work = self.displays[idx].work_area;
        if work.is_empty() {
            return None;
        }

        let target = match command {
            WindowCommand::LeftHalf => {
                let mid = work.left + work.width() / 2;
                RectPx::new(work.left, work.top, mid, work.bottom)
            }
            WindowCommand::RightHalf => {
                let mid = work.left + work.width() / 2;
                RectPx::new(mid, work.top, work.right, work.bottom)
            }
            WindowCommand::TopHalf => {
                let mid = work.top + work.height() / 2;
                RectPx::new(work.left, work.top, work.right, mid)
            }
            WindowCommand::BottomHalf => {
                let mid = work.top + work.height() / 2;
                RectPx::new(work.left, mid, work.right, work.bottom)
            }
            WindowCommand::TopThird
            | WindowCommand::MiddleThird
            | WindowCommand::BottomThird
            | WindowCommand::TopTwoThirds
            | WindowCommand::BottomTwoThirds => {
                let split1 = work.top + work.height() / 3;
                let split2 = work.top + (work.height() * 2) / 3;
                let (top, bottom) = match command {
                    WindowCommand::TopThird => (work.top, split1),
                    WindowCommand::MiddleThird => (split1, split2),
                    WindowCommand::BottomThird => (split2, work.bottom),
                    WindowCommand::TopTwoThirds => (work.top, split2),
                    WindowCommand::BottomTwoThirds => (split1, work.bottom),
                    _ => unreachable!(),
                };
                RectPx::new(work.left, top, work.right, bottom)
            }
            WindowCommand::Maximize => work,
            WindowCommand::Center => {
                let w = current.width().clamp(1, work.width());
                let h = current.height().clamp(1, work.height());
                centered_rect(w, h, &work)
            }
            WindowCommand::AlmostMaximize => {
                let w = ((work.width() as f64) * 0.9).floor() as i32;
                let h = ((work.height() as f64) * 0.9).floor() as i32;
                centered_rect(w.max(1), h.max(1), &work)
            }
            WindowCommand::NextDisplay | WindowCommand::PreviousDisplay => {
                if self.displays.len() < 2 {
                    return None;
                }
                let step = if *command == WindowCommand::NextDisplay {
                    1isize
                } else {
                    -1isize
                };
                let next_idx =
                    (idx as isize + step).rem_euclid(self.displays.len() as isize) as usize;
                let next_work = self.displays[next_idx].work_area;
                let w = current.width().clamp(1, next_work.width());
                let h = current.height().clamp(1, next_work.height());
                let fx = ratio_fraction(current.left - work.left, work.width() - current.width());
                let fy = ratio_fraction(current.top - work.top, work.height() - current.height());
                let x = next_work.left + (fx * f64::from(next_work.width() - w)).round() as i32;
                let y = next_work.top + (fy * f64::from(next_work.height() - h)).round() as i32;
                RectPx::from_xywh(x, y, w, h)
            }
            WindowCommand::Restore
            | WindowCommand::AutoTile
            | WindowCommand::AutoTileRatio(_)
            | WindowCommand::Swap
            | WindowCommand::Rotate
            | WindowCommand::RotateCcw => {
                unreachable!()
            }
        };

        let bounds = match command {
            WindowCommand::NextDisplay | WindowCommand::PreviousDisplay => {
                let step = if *command == WindowCommand::NextDisplay {
                    1isize
                } else {
                    -1isize
                };
                let next_idx =
                    (idx as isize + step).rem_euclid(self.displays.len() as isize) as usize;
                self.displays[next_idx].work_area
            }
            _ => work,
        };
        Some(target.clamp_to(&bounds))
    }

    /// Computes multi-window auto-tile layout on `display_idx` with clean gaps.
    pub fn auto_tile_layout(
        &self,
        window_count: usize,
        display_idx: usize,
        ratio: Option<&WindowSplitRatio>,
    ) -> Option<AutoTileLayout> {
        if window_count == 0 {
            return None;
        }
        let work = self.displays.get(display_idx)?.work_area;
        if work.is_empty() {
            return None;
        }
        let inner = work.inset(self.gap_px);
        let is_portrait = work.height() > work.width();

        if let Some(r) = ratio {
            return Some(self.weighted_auto_tile_layout(
                window_count,
                display_idx,
                &work,
                &inner,
                is_portrait,
                r,
            ));
        }

        let layout = match window_count {
            1 => {
                let rect = if work.width() >= 1700 {
                    let w = ((work.width() as f64) * 0.9).floor() as i32;
                    let h = ((work.height() as f64) * 0.9).floor() as i32;
                    centered_rect(w, h, &work)
                } else {
                    inner
                };
                AutoTileLayout::Single(rect.clamp_to(&work))
            }
            2 => {
                if is_portrait {
                    AutoTileLayout::Rows(weighted_rows(&[1, 1], &inner, self.gap_px))
                } else {
                    AutoTileLayout::Columns(weighted_columns(&[1, 1], &inner, self.gap_px))
                }
            }
            3 => {
                let wide_three_col = !is_portrait
                    && (work.width() >= 2200 || work.width() >= work.height() * 2)
                    && (inner.width() - 2 * self.gap_px) / 3 >= DEFAULT_MIN_WIDTH;
                if is_portrait {
                    AutoTileLayout::Rows(weighted_rows(&[1, 1, 1], &inner, self.gap_px))
                } else if wide_three_col {
                    AutoTileLayout::Columns(weighted_columns(&[1, 1, 1], &inner, self.gap_px))
                } else {
                    let cols = weighted_columns(&[55, 45], &inner, self.gap_px);
                    let stack = weighted_rows(&[1, 1], &cols[1], self.gap_px);
                    AutoTileLayout::MasterStack {
                        master: cols[0],
                        stack,
                    }
                }
            }
            4 => {
                if is_portrait && work.width() < 1000 {
                    AutoTileLayout::Rows(weighted_rows(&[1, 1, 1, 1], &inner, self.gap_px))
                } else {
                    AutoTileLayout::Grid {
                        columns: 2,
                        rows: 2,
                        cells: weighted_grid(&[1, 1], 2, &inner, self.gap_px),
                    }
                }
            }
            _ => {
                if work.width() >= 2000 && !is_portrait {
                    let mut cells = weighted_grid(&[1, 1, 1], 2, &inner, self.gap_px);
                    cells.truncate(window_count.min(6));
                    AutoTileLayout::Grid {
                        columns: 3,
                        rows: 2,
                        cells,
                    }
                } else {
                    return self.auto_tile_layout(4, display_idx, None);
                }
            }
        };

        Some(layout)
    }

    fn weighted_auto_tile_layout(
        &self,
        window_count: usize,
        display_idx: usize,
        work: &RectPx,
        inner: &RectPx,
        is_portrait: bool,
        ratio: &WindowSplitRatio,
    ) -> AutoTileLayout {
        let w = ratio.weights();
        match window_count {
            1 => {
                let total: u32 = w.iter().sum();
                let rect = if is_portrait {
                    let h =
                        ((i64::from(inner.height()) * i64::from(w[0])) / i64::from(total)) as i32;
                    RectPx::from_xywh(inner.left, inner.top, inner.width(), h.max(1))
                } else {
                    let width =
                        ((i64::from(inner.width()) * i64::from(w[0])) / i64::from(total)) as i32;
                    RectPx::from_xywh(inner.left, inner.top, width.max(1), inner.height())
                };
                AutoTileLayout::Single(rect.clamp_to(work))
            }
            2 => {
                let slice = &w[..2];
                if is_portrait {
                    AutoTileLayout::Rows(weighted_rows(slice, inner, self.gap_px))
                } else {
                    AutoTileLayout::Columns(weighted_columns(slice, inner, self.gap_px))
                }
            }
            3 => {
                if w.len() >= 3 {
                    let slice = &w[..3];
                    if is_portrait {
                        AutoTileLayout::Rows(weighted_rows(slice, inner, self.gap_px))
                    } else {
                        AutoTileLayout::Columns(weighted_columns(slice, inner, self.gap_px))
                    }
                } else if is_portrait {
                    AutoTileLayout::Rows(weighted_rows(&[w[0] * 2, w[1], w[1]], inner, self.gap_px))
                } else {
                    let cols = weighted_columns(&w[..2], inner, self.gap_px);
                    let stack = weighted_rows(&[1, 1], &cols[1], self.gap_px);
                    AutoTileLayout::MasterStack {
                        master: cols[0],
                        stack,
                    }
                }
            }
            _ => {
                if w.len() == 2 {
                    if is_portrait && work.width() < 1000 {
                        AutoTileLayout::Rows(weighted_rows(
                            &[w[0], w[0], w[1], w[1]],
                            inner,
                            self.gap_px,
                        ))
                    } else {
                        AutoTileLayout::Grid {
                            columns: 2,
                            rows: 2,
                            cells: weighted_grid(&w[..2], 2, inner, self.gap_px),
                        }
                    }
                } else if w.len() == 3 && window_count >= 5 && work.width() >= 2000 && !is_portrait
                {
                    let mut cells = weighted_grid(&w[..3], 2, inner, self.gap_px);
                    cells.truncate(window_count.min(6));
                    AutoTileLayout::Grid {
                        columns: 3,
                        rows: 2,
                        cells,
                    }
                } else {
                    self.auto_tile_layout(window_count, display_idx, None)
                        .unwrap_or(AutoTileLayout::Single(*work))
                }
            }
        }
    }

    /// Pass-2 rebalance when any window enforced a larger minimum width/height than its initial slot.
    /// Returns `None` when all slots already match within `<= 4` px.
    pub fn reflow(
        &self,
        layout: &AutoTileLayout,
        actual_sizes: &[(i32, i32)],
        work_area: &RectPx,
    ) -> Option<Vec<RectPx>> {
        let bounds = work_area.inset(self.gap_px);
        match layout {
            AutoTileLayout::Single(_) => None,
            AutoTileLayout::Columns(cells) => {
                if actual_sizes.len() != cells.len() || cells.is_empty() {
                    return None;
                }
                let gap = effective_gap(bounds.width(), cells.len(), self.gap_px);
                let avail_w = bounds.width() - gap * (cells.len() as i32 - 1);
                let initial: Vec<i32> = cells.iter().map(RectPx::width).collect();
                let actual: Vec<i32> = actual_sizes.iter().map(|s| s.0).collect();
                let widths = distribute_1d(avail_w, &initial, &actual, DEFAULT_MIN_WIDTH)?;
                let mut x = bounds.left;
                let mut out = Vec::with_capacity(widths.len());
                for w in widths {
                    let rect =
                        RectPx::from_xywh(x, bounds.top, w, bounds.height()).clamp_to(work_area);
                    out.push(rect);
                    x = (x + w + gap).min(bounds.right);
                }
                Some(out)
            }
            AutoTileLayout::Rows(cells) => {
                if actual_sizes.len() != cells.len() || cells.is_empty() {
                    return None;
                }
                let gap = effective_gap(bounds.height(), cells.len(), self.gap_px);
                let avail_h = bounds.height() - gap * (cells.len() as i32 - 1);
                let initial: Vec<i32> = cells.iter().map(RectPx::height).collect();
                let actual: Vec<i32> = actual_sizes.iter().map(|s| s.1).collect();
                let heights = distribute_1d(avail_h, &initial, &actual, DEFAULT_MIN_HEIGHT)?;
                let mut y = bounds.top;
                let mut out = Vec::with_capacity(heights.len());
                for h in heights {
                    let rect =
                        RectPx::from_xywh(bounds.left, y, bounds.width(), h).clamp_to(work_area);
                    out.push(rect);
                    y = (y + h + gap).min(bounds.bottom);
                }
                Some(out)
            }
            AutoTileLayout::MasterStack { master, stack } => {
                if stack.len() != 2 || actual_sizes.len() != 3 {
                    return None;
                }
                let col_gap = effective_gap(bounds.width(), 2, self.gap_px);
                let row_gap = effective_gap(bounds.height(), 2, self.gap_px);
                let avail_w = bounds.width() - col_gap;
                let avail_h = bounds.height() - row_gap;
                let col_w = distribute_1d(
                    avail_w,
                    &[master.width(), stack[0].width()],
                    &[actual_sizes[0].0, actual_sizes[1].0.max(actual_sizes[2].0)],
                    DEFAULT_MIN_WIDTH,
                );
                let row_h = distribute_1d(
                    avail_h,
                    &[stack[0].height(), stack[1].height()],
                    &[actual_sizes[1].1, actual_sizes[2].1],
                    DEFAULT_MIN_HEIGHT,
                );
                if col_w.is_none() && row_h.is_none() {
                    return None;
                }
                let w0 = col_w.as_ref().map_or(master.width(), |w| w[0]);
                let w1 = col_w.as_ref().map_or(stack[0].width(), |w| w[1]);
                let h1 = row_h.as_ref().map_or(stack[0].height(), |h| h[0]);
                let h2 = row_h.as_ref().map_or(stack[1].height(), |h| h[1]);
                let right_x =
                    (bounds.left + w0 + col_gap).min((bounds.right - w1).max(bounds.left));
                let bottom_y =
                    (bounds.top + h1 + row_gap).min((bounds.bottom - h2).max(bounds.top));
                Some(vec![
                    RectPx::from_xywh(bounds.left, bounds.top, w0, bounds.height())
                        .clamp_to(work_area),
                    RectPx::from_xywh(right_x, bounds.top, w1, h1).clamp_to(work_area),
                    RectPx::from_xywh(right_x, bottom_y, w1, h2).clamp_to(work_area),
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
                let col_gap = effective_gap(bounds.width(), *columns, self.gap_px);
                let row_gap = effective_gap(bounds.height(), *rows, self.gap_px);
                let avail_w = bounds.width() - col_gap * (*columns as i32 - 1);
                let avail_h = bounds.height() - row_gap * (*rows as i32 - 1);

                let init_col_w: Vec<i32> = (0..*columns).map(|c| cells[c].width()).collect();
                let act_col_w: Vec<i32> = (0..*columns)
                    .map(|col| {
                        (0..*rows)
                            .filter_map(|row| {
                                let idx = row * *columns + col;
                                actual_sizes.get(idx).map(|s| s.0)
                            })
                            .max()
                            .unwrap_or(init_col_w[col])
                    })
                    .collect();

                let init_row_h: Vec<i32> =
                    (0..*rows).map(|r| cells[r * *columns].height()).collect();
                let act_row_h: Vec<i32> = (0..*rows)
                    .map(|row| {
                        (0..*columns)
                            .filter_map(|col| {
                                let idx = row * *columns + col;
                                actual_sizes.get(idx).map(|s| s.1)
                            })
                            .max()
                            .unwrap_or(init_row_h[row])
                    })
                    .collect();

                let col_w = distribute_1d(avail_w, &init_col_w, &act_col_w, DEFAULT_MIN_WIDTH);
                let row_h = distribute_1d(avail_h, &init_row_h, &act_row_h, DEFAULT_MIN_HEIGHT);
                if col_w.is_none() && row_h.is_none() {
                    return None;
                }
                let final_w = col_w.unwrap_or(init_col_w);
                let final_h = row_h.unwrap_or(init_row_h);

                let mut result = Vec::with_capacity(actual_sizes.len());
                let mut y = bounds.top;
                for &h in &final_h {
                    let mut x = bounds.left;
                    for &w in &final_w {
                        if result.len() == actual_sizes.len() {
                            return Some(result);
                        }
                        result.push(RectPx::from_xywh(x, y, w, h).clamp_to(work_area));
                        x = (x + w + col_gap).min(bounds.right);
                    }
                    y = (y + h + row_gap).min(bounds.bottom);
                }
                Some(result)
            }
        }
    }

    fn is_covered_by_work_areas(&self, frame: &RectPx) -> bool {
        if frame.is_empty() {
            return false;
        }
        let mut intersections: Vec<RectPx> = self
            .displays
            .iter()
            .map(|d| d.work_area.intersection(frame))
            .filter(|r| !r.is_empty())
            .collect();
        intersections.sort_by_key(|r| r.top);
        let mut edges = Vec::with_capacity(2 + intersections.len() * 2);
        edges.push(frame.left);
        edges.push(frame.right);
        for rect in &intersections {
            edges.push(rect.left);
            edges.push(rect.right);
        }
        edges.sort_unstable();
        edges.dedup();

        for pair in edges.windows(2) {
            let (left, right) = (pair[0], pair[1]);
            if left >= right {
                continue;
            }
            let mut covered_y = frame.top;
            for rect in &intersections {
                if rect.left <= left && rect.right >= right {
                    if rect.top > covered_y {
                        break;
                    }
                    covered_y = covered_y.max(rect.bottom);
                    if covered_y >= frame.bottom {
                        break;
                    }
                }
            }
            if covered_y < frame.bottom {
                return false;
            }
        }
        true
    }
}

pub(crate) fn centered_rect(width: i32, height: i32, bounds: &RectPx) -> RectPx {
    let w = width.clamp(1, bounds.width().max(1));
    let h = height.clamp(1, bounds.height().max(1));
    let left = bounds.left + (bounds.width() - w) / 2;
    let top = bounds.top + (bounds.height() - h) / 2;
    RectPx::from_xywh(left, top, w, h)
}

fn ratio_fraction(offset: i32, travel: i32) -> f64 {
    if travel > 0 {
        (f64::from(offset) / f64::from(travel)).clamp(0.0, 1.0)
    } else {
        0.5
    }
}

fn effective_gap(span: i32, count: usize, desired_gap: i32) -> i32 {
    if count <= 1 || desired_gap <= 0 {
        return 0;
    }
    let gaps = (count - 1) as i32;
    let max_gap = (span - count as i32).max(0) / gaps;
    desired_gap.min(max_gap)
}

fn weighted_columns(weights: &[u32], rect: &RectPx, desired_gap: i32) -> Vec<RectPx> {
    let total: u32 = weights.iter().sum();
    if weights.is_empty() || total == 0 || rect.is_empty() {
        return Vec::new();
    }
    let gap = effective_gap(rect.width(), weights.len(), desired_gap);
    let avail = (rect.width() - gap * (weights.len() as i32 - 1)).max(weights.len() as i32);
    let mut prefix = 0u32;
    weights
        .iter()
        .enumerate()
        .map(|(idx, &w)| {
            let prev = prefix;
            prefix += w;
            let start_off = ((i64::from(avail) * i64::from(prev)) / i64::from(total)) as i32;
            let end_off = if idx + 1 == weights.len() {
                avail
            } else {
                ((i64::from(avail) * i64::from(prefix)) / i64::from(total)) as i32
            };
            let left = rect.left + start_off + idx as i32 * gap;
            let right = rect.left + end_off + idx as i32 * gap;
            RectPx::new(left, rect.top, right.max(left + 1), rect.bottom)
        })
        .collect()
}

fn weighted_rows(weights: &[u32], rect: &RectPx, desired_gap: i32) -> Vec<RectPx> {
    let total: u32 = weights.iter().sum();
    if weights.is_empty() || total == 0 || rect.is_empty() {
        return Vec::new();
    }
    let gap = effective_gap(rect.height(), weights.len(), desired_gap);
    let avail = (rect.height() - gap * (weights.len() as i32 - 1)).max(weights.len() as i32);
    let mut prefix = 0u32;
    weights
        .iter()
        .enumerate()
        .map(|(idx, &w)| {
            let prev = prefix;
            prefix += w;
            let start_off = ((i64::from(avail) * i64::from(prev)) / i64::from(total)) as i32;
            let end_off = if idx + 1 == weights.len() {
                avail
            } else {
                ((i64::from(avail) * i64::from(prefix)) / i64::from(total)) as i32
            };
            let top = rect.top + start_off + idx as i32 * gap;
            let bottom = rect.top + end_off + idx as i32 * gap;
            RectPx::new(rect.left, top, rect.right, bottom.max(top + 1))
        })
        .collect()
}

fn weighted_grid(col_weights: &[u32], rows: usize, rect: &RectPx, desired_gap: i32) -> Vec<RectPx> {
    let row_weights = vec![1u32; rows];
    weighted_rows(&row_weights, rect, desired_gap)
        .into_iter()
        .flat_map(|row_rect| weighted_columns(col_weights, &row_rect, desired_gap))
        .collect()
}

fn distribute_1d(
    total: i32,
    initial: &[i32],
    actual: &[i32],
    min_flexible: i32,
) -> Option<Vec<i32>> {
    let init_f: Vec<f64> = initial.iter().map(|&v| f64::from(v)).collect();
    let act_f: Vec<f64> = actual.iter().map(|&v| f64::from(v)).collect();
    let solved = lumen_domain::window_layout::distribute_1d(
        f64::from(total),
        &init_f,
        &act_f,
        f64::from(min_flexible),
    )?;
    Some(solved.into_iter().map(|v| v.round() as i32).collect())
}

/// Summary of executing a [`WindowCommand`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowExecReport {
    pub moved_count: usize,
    pub skipped_elevated: usize,
    pub restored_count: usize,
    pub message: Option<String>,
}

/// Outcome of attempting to move/resize a single window handle.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetBoundsStatus {
    Applied,
    AccessDenied,
    Failed,
}

#[cfg(any(windows, test))]
trait WindowPlatform {
    fn displays(&self) -> Result<Vec<DisplayWorkArea>>;
    fn visible_windows(&self, launcher_hwnd: Option<isize>) -> Result<Vec<(isize, RectPx)>>;
    fn window_rect(&self, hwnd: isize) -> Option<RectPx>;
    fn set_window_rect(&mut self, hwnd: isize, target: &RectPx) -> SetBoundsStatus;
    fn foreground_window(&self) -> Option<isize>;
    fn is_window_elevated(&self, _hwnd: isize) -> bool {
        false
    }
}

/// Stateful controller executing window commands and maintaining per-window + batch restore history.
pub struct WindowController {
    history: Vec<(isize, RectPx)>,
    batch_history: Vec<(isize, RectPx)>,
    gap_px: i32,
}

impl Default for WindowController {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowController {
    pub fn new() -> Self {
        Self {
            history: Vec::new(),
            batch_history: Vec::new(),
            gap_px: DEFAULT_GAP_PX,
        }
    }

    pub fn with_gap(gap_px: i32) -> Self {
        Self {
            history: Vec::new(),
            batch_history: Vec::new(),
            gap_px: gap_px.max(0),
        }
    }

    pub fn gap_px(&self) -> i32 {
        self.gap_px
    }

    pub fn history(&self) -> &[(isize, RectPx)] {
        &self.history
    }

    pub fn batch_history(&self) -> &[(isize, RectPx)] {
        &self.batch_history
    }

    /// Executes `cmd` against `target_hwnd` (or the foreground/eligible monitor windows),
    /// tracking restore frames and cleanly skipping UIPI-protected elevated windows.
    pub fn execute(
        &mut self,
        cmd: &WindowCommand,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
    ) -> Result<WindowExecReport> {
        self.execute_localized(cmd, target_hwnd, launcher_hwnd, false)
    }

    /// Localized variant of [`Self::execute`] producing Chinese errors/UIPI notices when `is_zh` is `true`.
    pub fn execute_localized(
        &mut self,
        cmd: &WindowCommand,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        #[cfg(windows)]
        {
            let mut backend = Win32WindowPlatform;
            self.execute_with_backend(&mut backend, cmd, target_hwnd, launcher_hwnd, is_zh)
        }
        #[cfg(not(windows))]
        {
            let _ = (cmd, target_hwnd, launcher_hwnd);
            bail!(
                "{}",
                localize(
                    is_zh,
                    "窗口管理仅支持在 Windows 上执行",
                    "window management execution is only supported on Windows",
                )
            )
        }
    }
}

#[cfg(any(windows, test))]
struct MonitorEligibleWindows {
    display_idx: usize,
    eligible: Vec<(isize, RectPx)>,
    skipped_elevated: usize,
}

#[cfg(any(windows, test))]
impl WindowController {
    fn execute_with_backend(
        &mut self,
        backend: &mut dyn WindowPlatform,
        cmd: &WindowCommand,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let displays = backend.displays()?;
        if displays.is_empty() {
            bail!(
                "{}",
                localize(is_zh, "未检测到可用显示器", "no active monitors available")
            );
        }
        let planner = WindowLayoutPlanner::with_gap(displays, self.gap_px);

        match cmd {
            WindowCommand::AutoTile => {
                self.execute_auto_tile(backend, &planner, target_hwnd, launcher_hwnd, None, is_zh)
            }
            WindowCommand::AutoTileRatio(ratio) => self.execute_auto_tile(
                backend,
                &planner,
                target_hwnd,
                launcher_hwnd,
                Some(ratio),
                is_zh,
            ),
            WindowCommand::Swap => {
                self.swap_windows(backend, &planner, target_hwnd, launcher_hwnd, is_zh)
            }
            WindowCommand::Rotate => {
                self.rotate_windows(backend, &planner, target_hwnd, launcher_hwnd, true, is_zh)
            }
            WindowCommand::RotateCcw => {
                self.rotate_windows(backend, &planner, target_hwnd, launcher_hwnd, false, is_zh)
            }
            WindowCommand::Restore => {
                self.execute_restore(backend, &planner, target_hwnd, launcher_hwnd, is_zh)
            }
            _ => self.execute_single(backend, &planner, cmd, target_hwnd, launcher_hwnd, is_zh),
        }
    }

    fn execute_single(
        &mut self,
        backend: &mut dyn WindowPlatform,
        planner: &WindowLayoutPlanner,
        cmd: &WindowCommand,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let hwnd = self
            .resolve_target_hwnd(backend, target_hwnd, launcher_hwnd)
            .with_context(|| {
                localize(
                    is_zh,
                    "未找到可操作的目标窗口",
                    "no eligible target window found",
                )
            })?;
        let current = backend.window_rect(hwnd).with_context(|| {
            localize(
                is_zh,
                "无法读取目标窗口位置和大小",
                "unable to read target window bounds",
            )
        })?;

        if matches!(
            cmd,
            WindowCommand::NextDisplay | WindowCommand::PreviousDisplay
        ) && planner.displays().len() < 2
        {
            bail!(
                "{}",
                localize(is_zh, "未检测到其他显示器", "no other display connected")
            );
        }

        let target = planner.placement(cmd, &current, None).with_context(|| {
            localize(
                is_zh,
                "无法计算目标窗口布局",
                "window layout could not be computed",
            )
        })?;
        if approx_equal_rect(&current, &target) {
            return Ok(WindowExecReport::default());
        }

        match backend.set_window_rect(hwnd, &target) {
            SetBoundsStatus::Applied => {
                self.forget_single(hwnd);
                self.history.push((hwnd, current));
                if self.history.len() > HISTORY_CAPACITY {
                    self.history.remove(0);
                }
                if self.batch_history.iter().any(|(h, _)| *h == hwnd) {
                    self.batch_history.clear();
                }
                Ok(WindowExecReport {
                    moved_count: 1,
                    skipped_elevated: 0,
                    restored_count: 0,
                    message: None,
                })
            }
            SetBoundsStatus::AccessDenied => Ok(WindowExecReport {
                moved_count: 0,
                skipped_elevated: 1,
                restored_count: 0,
                message: Some(localize(
                    is_zh,
                    "已跳过高权限窗口（UIPI 保护）",
                    "Skipped elevated target window (UIPI)",
                )),
            }),
            SetBoundsStatus::Failed => bail!(
                "{}",
                localize(is_zh, "移动目标窗口失败", "failed to move target window")
            ),
        }
    }

    fn execute_restore(
        &mut self,
        backend: &mut dyn WindowPlatform,
        planner: &WindowLayoutPlanner,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let resolved = self.resolve_target_hwnd(backend, target_hwnd, launcher_hwnd);
        let should_restore_batch = !self.batch_history.is_empty()
            && resolved.is_none_or(|hwnd| {
                self.batch_history.iter().any(|(h, _)| *h == hwnd)
                    || !self.history.iter().any(|(h, _)| *h == hwnd)
            });

        if should_restore_batch {
            let entries = std::mem::take(&mut self.batch_history);
            let mut restored_count = 0usize;
            let mut skipped_elevated = 0usize;
            for (hwnd, prev) in entries {
                let Some(current) = backend.window_rect(hwnd) else {
                    continue;
                };
                let Some(target) =
                    planner.placement(&WindowCommand::Restore, &current, Some(&prev))
                else {
                    continue;
                };
                match backend.set_window_rect(hwnd, &target) {
                    SetBoundsStatus::Applied => restored_count += 1,
                    SetBoundsStatus::AccessDenied => skipped_elevated += 1,
                    SetBoundsStatus::Failed => {}
                }
            }
            return Ok(WindowExecReport {
                moved_count: restored_count,
                skipped_elevated,
                restored_count,
                message: None,
            });
        }

        let hwnd = resolved.with_context(|| {
            localize(is_zh, "没有可恢复的目标窗口", "no target window to restore")
        })?;
        let Some(pos) = self.history.iter().rposition(|(h, _)| *h == hwnd) else {
            bail!(
                "{}",
                localize(
                    is_zh,
                    "没有可恢复的窗口尺寸记录",
                    "no previous frame saved for target window",
                )
            );
        };
        let (_, prev) = self.history.remove(pos);
        let current = backend.window_rect(hwnd).with_context(|| {
            localize(
                is_zh,
                "无法读取目标窗口位置和大小",
                "unable to read target window bounds",
            )
        })?;
        let target = planner
            .placement(&WindowCommand::Restore, &current, Some(&prev))
            .with_context(|| {
                localize(
                    is_zh,
                    "恢复窗口位置超出显示器边界",
                    "restore placement out of bounds",
                )
            })?;
        if approx_equal_rect(&current, &target) {
            return Ok(WindowExecReport {
                moved_count: 0,
                skipped_elevated: 0,
                restored_count: 1,
                message: None,
            });
        }
        match backend.set_window_rect(hwnd, &target) {
            SetBoundsStatus::Applied => Ok(WindowExecReport {
                moved_count: 1,
                skipped_elevated: 0,
                restored_count: 1,
                message: None,
            }),
            SetBoundsStatus::AccessDenied => {
                self.history.push((hwnd, prev));
                Ok(WindowExecReport {
                    moved_count: 0,
                    skipped_elevated: 1,
                    restored_count: 0,
                    message: Some(localize(
                        is_zh,
                        "已跳过高权限窗口（UIPI 保护）",
                        "Skipped elevated target window (UIPI)",
                    )),
                })
            }
            SetBoundsStatus::Failed => {
                self.history.push((hwnd, prev));
                bail!(
                    "{}",
                    localize(is_zh, "恢复目标窗口失败", "failed to restore target window")
                )
            }
        }
    }

    fn execute_auto_tile(
        &mut self,
        backend: &mut dyn WindowPlatform,
        planner: &WindowLayoutPlanner,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        ratio: Option<&WindowSplitRatio>,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let candidates = backend.visible_windows(launcher_hwnd)?;
        if candidates.is_empty() {
            bail!(
                "{}",
                localize(
                    is_zh,
                    "没有可平铺的可见窗口",
                    "no eligible visible windows to tile",
                )
            );
        }
        let active = self.resolve_target_hwnd(backend, target_hwnd, launcher_hwnd);
        let anchor_rect = active
            .and_then(|hwnd| {
                candidates
                    .iter()
                    .find(|(h, _)| *h == hwnd)
                    .map(|(_, r)| *r)
                    .or_else(|| backend.window_rect(hwnd))
            })
            .unwrap_or(candidates[0].1);

        let display_idx = planner.display_index_for(&anchor_rect).with_context(|| {
            localize(
                is_zh,
                "无法定位当前显示器以自动分屏",
                "unable to resolve monitor for auto-tile",
            )
        })?;
        let work_area = planner.displays()[display_idx].work_area;

        let mut on_display: Vec<(isize, RectPx)> = candidates
            .into_iter()
            .filter(|(_, rect)| planner.display_index_for(rect) == Some(display_idx))
            .collect();
        if on_display.is_empty() {
            bail!(
                "{}",
                localize(
                    is_zh,
                    "当前显示器上没有可平铺的窗口",
                    "no eligible windows on active monitor",
                )
            );
        }

        let layout = planner
            .auto_tile_layout(on_display.len(), display_idx, ratio)
            .with_context(|| {
                localize(
                    is_zh,
                    "无法计算自动分屏布局",
                    "unable to compute auto-tile layout",
                )
            })?;
        let initial_cells = layout.cells();
        on_display.truncate(initial_cells.len());

        let selected: Vec<(isize, RectPx)> = match &layout {
            AutoTileLayout::MasterStack { .. } => {
                let master_idx = active
                    .and_then(|hwnd| on_display.iter().position(|(h, _)| *h == hwnd))
                    .unwrap_or(0);
                let master = on_display.remove(master_idx);
                on_display.sort_by_key(|(_, r)| (r.top, r.left));
                let mut ordered = Vec::with_capacity(1 + on_display.len());
                ordered.push(master);
                ordered.extend(on_display);
                ordered
            }
            AutoTileLayout::Columns(_) => {
                on_display.sort_by_key(|(_, r)| (r.left, r.top));
                on_display
            }
            AutoTileLayout::Rows(_) | AutoTileLayout::Grid { .. } | AutoTileLayout::Single(_) => {
                on_display.sort_by_key(|(_, r)| (r.top, r.left));
                on_display
            }
        };

        let existing_saved: HashMap<isize, RectPx> = self.batch_history.iter().copied().collect();
        let mut next_batch_history = Vec::with_capacity(selected.len());
        let mut moved_count = 0usize;
        let mut skipped_elevated = 0usize;
        let mut actual_frames = Vec::with_capacity(selected.len());
        let mut movable = Vec::with_capacity(selected.len());

        for ((hwnd, orig_rect), cell) in selected.into_iter().zip(initial_cells) {
            if approx_equal_rect(&orig_rect, &cell) {
                next_batch_history.push((hwnd, *existing_saved.get(&hwnd).unwrap_or(&orig_rect)));
                actual_frames.push(orig_rect);
                movable.push((hwnd, orig_rect, true));
                moved_count += 1;
                continue;
            }
            match backend.set_window_rect(hwnd, &cell) {
                SetBoundsStatus::Applied => {
                    next_batch_history
                        .push((hwnd, *existing_saved.get(&hwnd).unwrap_or(&orig_rect)));
                    let actual = backend.window_rect(hwnd).unwrap_or(cell);
                    actual_frames.push(actual);
                    movable.push((hwnd, actual, true));
                    moved_count += 1;
                }
                SetBoundsStatus::AccessDenied => {
                    skipped_elevated += 1;
                    actual_frames.push(orig_rect);
                    movable.push((hwnd, orig_rect, false));
                }
                SetBoundsStatus::Failed => {
                    actual_frames.push(orig_rect);
                    movable.push((hwnd, orig_rect, false));
                }
            }
        }

        if !next_batch_history.is_empty() {
            self.batch_history = next_batch_history;
        }

        let actual_sizes: Vec<(i32, i32)> = actual_frames
            .iter()
            .map(|r| (r.width(), r.height()))
            .collect();
        if let Some(reflowed) = planner.reflow(&layout, &actual_sizes, &work_area) {
            for ((hwnd, current_rect, ok), cell) in movable.into_iter().zip(reflowed) {
                if !ok || approx_equal_rect(&current_rect, &cell) {
                    continue;
                }
                match backend.set_window_rect(hwnd, &cell) {
                    SetBoundsStatus::Applied => {}
                    SetBoundsStatus::AccessDenied => skipped_elevated += 1,
                    SetBoundsStatus::Failed => {}
                }
            }
        }

        Ok(WindowExecReport {
            moved_count,
            skipped_elevated,
            restored_count: 0,
            message: (skipped_elevated > 0).then(|| {
                if is_zh {
                    format!("已跳过 {skipped_elevated} 个高权限窗口（UIPI 保护）")
                } else {
                    format!("Skipped {skipped_elevated} elevated window(s) due to UIPI")
                }
            }),
        })
    }

    fn resolve_target_hwnd(
        &self,
        backend: &dyn WindowPlatform,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
    ) -> Option<isize> {
        if let Some(hwnd) = target_hwnd
            && Some(hwnd) != launcher_hwnd
            && hwnd != 0
        {
            return Some(hwnd);
        }
        if let Some(fg) = backend.foreground_window()
            && Some(fg) != launcher_hwnd
            && fg != 0
        {
            return Some(fg);
        }
        backend
            .visible_windows(launcher_hwnd)
            .ok()
            .and_then(|list| list.first().map(|(h, _)| *h))
    }

    fn forget_single(&mut self, hwnd: isize) {
        self.history.retain(|(h, _)| *h != hwnd);
    }

    fn collect_eligible_monitor_windows(
        &self,
        backend: &dyn WindowPlatform,
        planner: &WindowLayoutPlanner,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        is_zh: bool,
    ) -> Result<MonitorEligibleWindows> {
        let candidates = backend.visible_windows(launcher_hwnd)?;
        if candidates.is_empty() {
            bail!(
                "{}",
                localize(
                    is_zh,
                    "没有可操作的可见窗口",
                    "no eligible visible windows available",
                )
            );
        }
        let active = self.resolve_target_hwnd(backend, target_hwnd, launcher_hwnd);
        let anchor_rect = active
            .and_then(|hwnd| {
                candidates
                    .iter()
                    .find(|(h, _)| *h == hwnd)
                    .map(|(_, r)| *r)
                    .or_else(|| backend.window_rect(hwnd))
            })
            .unwrap_or(candidates[0].1);

        let display_idx = planner.display_index_for(&anchor_rect).with_context(|| {
            localize(
                is_zh,
                "无法定位当前显示器",
                "unable to resolve active monitor",
            )
        })?;

        let mut eligible = Vec::new();
        let mut skipped_elevated = 0usize;
        for (hwnd, rect) in candidates {
            if planner.display_index_for(&rect) != Some(display_idx) {
                continue;
            }
            if backend.is_window_elevated(hwnd) {
                skipped_elevated += 1;
                continue;
            }
            eligible.push((hwnd, rect));
        }
        Ok(MonitorEligibleWindows {
            display_idx,
            eligible,
            skipped_elevated,
        })
    }

    fn apply_permuted_frames(
        &mut self,
        backend: &mut dyn WindowPlatform,
        selected: &[(isize, RectPx)],
        target_rects: &[lumen_domain::window_layout::Rect],
        work_area: &RectPx,
        mut skipped_elevated: usize,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let mut applied_rollbacks: Vec<(isize, RectPx)> = Vec::with_capacity(selected.len());
        let mut next_batch_history = Vec::with_capacity(selected.len());
        let mut moved_count = 0usize;

        for (&(hwnd, orig_rect), domain_target) in selected.iter().zip(target_rects.iter()) {
            let target = domain_rect_to_px(*domain_target).clamp_to(work_area);
            if approx_equal_rect(&orig_rect, &target) {
                next_batch_history.push((hwnd, orig_rect));
                continue;
            }
            match backend.set_window_rect(hwnd, &target) {
                SetBoundsStatus::Applied => {
                    applied_rollbacks.push((hwnd, orig_rect));
                    next_batch_history.push((hwnd, orig_rect));
                    moved_count += 1;
                }
                SetBoundsStatus::AccessDenied => {
                    skipped_elevated += 1;
                    // Strictly avoid partial half-swaps when an unexpected UIPI denial occurs.
                    for (prev_hwnd, prev_rect) in applied_rollbacks.into_iter().rev() {
                        let _ = backend.set_window_rect(prev_hwnd, &prev_rect);
                    }
                    return Ok(WindowExecReport {
                        moved_count: 0,
                        skipped_elevated,
                        restored_count: 0,
                        message: Some(if is_zh {
                            format!("已跳过 {skipped_elevated} 个高权限窗口（UIPI 保护）")
                        } else {
                            format!("Skipped {skipped_elevated} elevated window(s) due to UIPI")
                        }),
                    });
                }
                SetBoundsStatus::Failed => {
                    for (prev_hwnd, prev_rect) in applied_rollbacks.into_iter().rev() {
                        let _ = backend.set_window_rect(prev_hwnd, &prev_rect);
                    }
                    bail!(
                        "{}",
                        localize(is_zh, "移动目标窗口失败", "failed to move target window")
                    );
                }
            }
        }

        if moved_count > 0 {
            for &(hwnd, _) in &next_batch_history {
                self.forget_single(hwnd);
            }
            self.batch_history = next_batch_history;
        }

        Ok(WindowExecReport {
            moved_count,
            skipped_elevated,
            restored_count: 0,
            message: (skipped_elevated > 0).then(|| {
                if is_zh {
                    format!("已跳过 {skipped_elevated} 个高权限窗口（UIPI 保护）")
                } else {
                    format!("Skipped {skipped_elevated} elevated window(s) due to UIPI")
                }
            }),
        })
    }

    fn swap_windows(
        &mut self,
        backend: &mut dyn WindowPlatform,
        planner: &WindowLayoutPlanner,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let MonitorEligibleWindows {
            display_idx,
            mut eligible,
            skipped_elevated,
        } = self.collect_eligible_monitor_windows(
            backend,
            planner,
            target_hwnd,
            launcher_hwnd,
            is_zh,
        )?;
        if eligible.len() < 2 {
            if skipped_elevated > 0 {
                return Ok(WindowExecReport {
                    moved_count: 0,
                    skipped_elevated,
                    restored_count: 0,
                    message: Some(if is_zh {
                        format!("已跳过 {skipped_elevated} 个高权限窗口（UIPI 保护）")
                    } else {
                        format!("Skipped {skipped_elevated} elevated window(s) due to UIPI")
                    }),
                });
            }
            bail!(
                "{}",
                localize(
                    is_zh,
                    "当前显示器至少需要 2 个可操作窗口才能互换位置",
                    "at least 2 eligible windows on active monitor are required to swap",
                )
            );
        }

        let work_area = planner.displays()[display_idx].work_area;
        let is_portrait = work_area.height() > work_area.width();
        eligible.truncate(4);
        if is_portrait {
            eligible.sort_by_key(|(_, r)| (r.top, r.left));
        } else {
            eligible.sort_by_key(|(_, r)| (r.left, r.top));
        }

        let current_frames: Vec<lumen_domain::window_layout::Rect> =
            eligible.iter().map(|(_, r)| px_to_domain_rect(r)).collect();
        let target_frames = lumen_domain::window_layout::swap_frames(&current_frames)
            .with_context(|| {
                localize(
                    is_zh,
                    "无法计算互换窗口位置",
                    "unable to compute swapped frames",
                )
            })?;

        self.apply_permuted_frames(
            backend,
            &eligible,
            &target_frames,
            &work_area,
            skipped_elevated,
            is_zh,
        )
    }

    fn rotate_windows(
        &mut self,
        backend: &mut dyn WindowPlatform,
        planner: &WindowLayoutPlanner,
        target_hwnd: Option<isize>,
        launcher_hwnd: Option<isize>,
        clockwise: bool,
        is_zh: bool,
    ) -> Result<WindowExecReport> {
        let MonitorEligibleWindows {
            display_idx,
            mut eligible,
            skipped_elevated,
        } = self.collect_eligible_monitor_windows(
            backend,
            planner,
            target_hwnd,
            launcher_hwnd,
            is_zh,
        )?;
        if eligible.len() < 2 {
            if skipped_elevated > 0 {
                return Ok(WindowExecReport {
                    moved_count: 0,
                    skipped_elevated,
                    restored_count: 0,
                    message: Some(if is_zh {
                        format!("已跳过 {skipped_elevated} 个高权限窗口（UIPI 保护）")
                    } else {
                        format!("Skipped {skipped_elevated} elevated window(s) due to UIPI")
                    }),
                });
            }
            bail!(
                "{}",
                localize(
                    is_zh,
                    "当前显示器至少需要 2 个可操作窗口才能轮换位置",
                    "at least 2 eligible windows on active monitor are required to rotate",
                )
            );
        }

        let work_area = planner.displays()[display_idx].work_area;
        eligible.truncate(4);
        sort_windows_for_rotation(&mut eligible);

        let current_frames: Vec<lumen_domain::window_layout::Rect> =
            eligible.iter().map(|(_, r)| px_to_domain_rect(r)).collect();
        let target_frames = lumen_domain::window_layout::rotate_frames(&current_frames, clockwise)
            .with_context(|| {
                localize(
                    is_zh,
                    "无法计算轮换窗口位置",
                    "unable to compute rotated frames",
                )
            })?;

        self.apply_permuted_frames(
            backend,
            &eligible,
            &target_frames,
            &work_area,
            skipped_elevated,
            is_zh,
        )
    }
}

#[cfg(any(windows, test))]
fn px_to_domain_rect(r: &RectPx) -> lumen_domain::window_layout::Rect {
    lumen_domain::window_layout::Rect::new(
        f64::from(r.left),
        f64::from(r.top),
        f64::from(r.width()),
        f64::from(r.height()),
    )
}

#[cfg(any(windows, test))]
fn domain_rect_to_px(r: lumen_domain::window_layout::Rect) -> RectPx {
    RectPx::from_xywh(
        r.x.round() as i32,
        r.y.round() as i32,
        r.width.round() as i32,
        r.height.round() as i32,
    )
}

#[cfg(any(windows, test))]
fn sort_windows_for_rotation(windows: &mut [(isize, RectPx)]) {
    if windows.len() <= 1 {
        return;
    }
    if windows.len() == 2 {
        let dy = (windows[0].1.center_y() - windows[1].1.center_y()).abs();
        let dx = (windows[0].1.center_x() - windows[1].1.center_x()).abs();
        if dy > dx {
            windows.sort_by_key(|(_, r)| (r.center_y(), r.center_x()));
        } else {
            windows.sort_by_key(|(_, r)| (r.center_x(), r.center_y()));
        }
        return;
    }

    let min_cx = windows.iter().map(|(_, r)| r.center_x()).min().unwrap_or(0);
    let max_cx = windows.iter().map(|(_, r)| r.center_x()).max().unwrap_or(0);
    let min_cy = windows.iter().map(|(_, r)| r.center_y()).min().unwrap_or(0);
    let max_cy = windows.iter().map(|(_, r)| r.center_y()).max().unwrap_or(0);
    let min_w = windows
        .iter()
        .map(|(_, r)| r.width())
        .min()
        .unwrap_or(1)
        .max(1);
    let min_h = windows
        .iter()
        .map(|(_, r)| r.height())
        .min()
        .unwrap_or(1)
        .max(1);

    // Collinear columns (e.g., 3 side-by-side panes): order left-to-right.
    if max_cy - min_cy <= min_h / 3 {
        windows.sort_by_key(|(_, r)| (r.center_x(), r.center_y()));
        return;
    }
    // Collinear rows (e.g., 3 or 4 stacked portrait panes): order top-to-bottom.
    if max_cx - min_cx <= min_w / 3 {
        windows.sort_by_key(|(_, r)| (r.center_y(), r.center_x()));
        return;
    }

    // 2D layouts (Master-Stack 3 panes or 2x2 Grid 4 panes): sort clockwise around centroid
    // starting from West (-pi) -> Top-Left -> Top-Right -> Bottom-Right -> Bottom-Left.
    let n = windows.len() as f64;
    let mean_x: f64 = windows
        .iter()
        .map(|(_, r)| f64::from(r.center_x()))
        .sum::<f64>()
        / n;
    let mean_y: f64 = windows
        .iter()
        .map(|(_, r)| f64::from(r.center_y()))
        .sum::<f64>()
        / n;
    let cw_angle = |r: &RectPx| -> f64 {
        let dx = f64::from(r.center_x()) - mean_x;
        let dy = f64::from(r.center_y()) - mean_y;
        if dy.abs() < 1e-6 && dx < 0.0 {
            -std::f64::consts::PI
        } else {
            dy.atan2(dx)
        }
    };
    windows.sort_by(|(_, a), (_, b)| {
        cw_angle(a)
            .total_cmp(&cw_angle(b))
            .then_with(|| a.top.cmp(&b.top))
            .then_with(|| a.left.cmp(&b.left))
    });
}

#[cfg(any(windows, test))]
fn approx_equal_rect(lhs: &RectPx, rhs: &RectPx) -> bool {
    (lhs.left - rhs.left).abs() <= 1
        && (lhs.top - rhs.top).abs() <= 1
        && (lhs.right - rhs.right).abs() <= 1
        && (lhs.bottom - rhs.bottom).abs() <= 1
}

#[cfg(windows)]
struct Win32WindowPlatform;

#[cfg(windows)]
impl Win32WindowPlatform {
    fn rect_from_win32(r: windows::Win32::Foundation::RECT) -> RectPx {
        RectPx::new(r.left, r.top, r.right, r.bottom)
    }

    fn outer_rect(hwnd: windows::Win32::Foundation::HWND) -> Option<RectPx> {
        use windows::Win32::Foundation::RECT;
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

        let mut rect = RECT::default();
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
        let converted = Self::rect_from_win32(rect);
        (!converted.is_empty()).then_some(converted)
    }

    fn visible_frame_rect(hwnd: windows::Win32::Foundation::HWND) -> Option<RectPx> {
        use std::mem::size_of;
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};

        let mut rect = RECT::default();
        let res = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut rect).cast(),
                size_of::<RECT>() as u32,
            )
        };
        if res.is_ok() {
            let converted = Self::rect_from_win32(rect);
            if !converted.is_empty() {
                return Some(converted);
            }
        }
        Self::outer_rect(hwnd)
    }

    fn is_cloaked(hwnd: windows::Win32::Foundation::HWND) -> bool {
        use std::mem::size_of;
        use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};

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

    fn is_eligible_window(
        hwnd: windows::Win32::Foundation::HWND,
        shell_hwnd: windows::Win32::Foundation::HWND,
        launcher_hwnd: Option<isize>,
    ) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{
            GA_ROOTOWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClassNameW, GetWindowLongPtrW,
            GetWindowTextW, IsIconic, IsWindowVisible, WS_CHILD, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW,
        };

        if hwnd.0.is_null() || hwnd == shell_hwnd {
            return false;
        }
        if launcher_hwnd == Some(hwnd.0 as isize) {
            return false;
        }
        if unsafe { !IsWindowVisible(hwnd).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
            return false;
        }
        if unsafe { GetAncestor(hwnd, GA_ROOTOWNER) } != hwnd {
            return false;
        }
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        if (style & WS_CHILD.0) != 0 {
            return false;
        }
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0 {
            return false;
        }
        if Self::is_cloaked(hwnd) {
            return false;
        }

        let mut class_buf = [0u16; 128];
        let class_len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
        if class_len > 0 {
            let class_name = String::from_utf16_lossy(&class_buf[..class_len as usize]);
            if matches!(
                class_name.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
            ) {
                return false;
            }
        }

        let mut title_buf = [0u16; 64];
        let title_len = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
        if title_len <= 0 {
            return false;
        }

        Self::visible_frame_rect(hwnd).is_some()
    }
}

#[cfg(windows)]
impl WindowPlatform for Win32WindowPlatform {
    fn displays(&self) -> Result<Vec<DisplayWorkArea>> {
        use std::mem::size_of;
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
        use windows_core::BOOL;

        unsafe extern "system" fn enum_monitors_proc(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetMonitorInfoW(hmonitor, &mut info).as_bool() } {
                let out = unsafe { &mut *(lparam.0 as *mut Vec<DisplayWorkArea>) };
                out.push(DisplayWorkArea {
                    monitor: Win32WindowPlatform::rect_from_win32(info.rcMonitor),
                    work_area: Win32WindowPlatform::rect_from_win32(info.rcWork),
                    is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
                });
            }
            BOOL(1)
        }

        let mut collected: Vec<DisplayWorkArea> = Vec::new();
        let ptr = (&raw mut collected) as isize;
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(enum_monitors_proc), LPARAM(ptr)) };
        collected.sort_by_key(|d| (!d.is_primary, d.monitor.left, d.monitor.top));
        Ok(collected)
    }

    fn visible_windows(&self, launcher_hwnd: Option<isize>) -> Result<Vec<(isize, RectPx)>> {
        use windows::Win32::Foundation::{HWND, LPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetShellWindow};
        use windows_core::BOOL;

        struct EnumCtx {
            shell_hwnd: HWND,
            launcher_hwnd: Option<isize>,
            results: Vec<(isize, RectPx)>,
        }

        unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx) };
            if Win32WindowPlatform::is_eligible_window(hwnd, ctx.shell_hwnd, ctx.launcher_hwnd)
                && let Some(rect) = Win32WindowPlatform::visible_frame_rect(hwnd)
            {
                ctx.results.push((hwnd.0 as isize, rect));
            }
            BOOL(1)
        }

        let mut ctx = EnumCtx {
            shell_hwnd: unsafe { GetShellWindow() },
            launcher_hwnd,
            results: Vec::new(),
        };
        let ptr = (&raw mut ctx) as isize;
        unsafe { EnumWindows(Some(enum_windows_proc), LPARAM(ptr)) }
            .context("EnumWindows failed")?;
        Ok(ctx.results)
    }

    fn window_rect(&self, hwnd: isize) -> Option<RectPx> {
        use std::ffi::c_void;
        use windows::Win32::Foundation::HWND;

        Self::visible_frame_rect(HWND(hwnd as *mut c_void))
    }

    fn set_window_rect(&mut self, hwnd: isize, target: &RectPx) -> SetBoundsStatus {
        use std::ffi::c_void;
        use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
        };
        use windows_core::HRESULT;

        let handle = HWND(hwnd as *mut c_void);
        if unsafe { IsZoomed(handle).as_bool() } {
            let _ = unsafe { ShowWindow(handle, SW_RESTORE) };
        }

        // Compensate for Windows 10/11 invisible DWM resize/shadow margins.
        let (adj_left, adj_top, adj_w, adj_h) =
            match (Self::outer_rect(handle), Self::visible_frame_rect(handle)) {
                (Some(outer), Some(visible)) => {
                    let inset_l = visible.left - outer.left;
                    let inset_t = visible.top - outer.top;
                    let inset_r = outer.right - visible.right;
                    let inset_b = outer.bottom - visible.bottom;
                    (
                        target.left - inset_l,
                        target.top - inset_t,
                        target.width() + inset_l + inset_r,
                        target.height() + inset_t + inset_b,
                    )
                }
                _ => (target.left, target.top, target.width(), target.height()),
            };

        match unsafe {
            SetWindowPos(
                handle,
                None,
                adj_left,
                adj_top,
                adj_w,
                adj_h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            )
        } {
            Ok(()) => SetBoundsStatus::Applied,
            Err(err) if err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => {
                SetBoundsStatus::AccessDenied
            }
            Err(_) => SetBoundsStatus::Failed,
        }
    }

    fn foreground_window(&self) -> Option<isize> {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

        let fg = unsafe { GetForegroundWindow() };
        (!fg.0.is_null()).then_some(fg.0 as isize)
    }

    fn is_window_elevated(&self, hwnd: isize) -> bool {
        use std::ffi::c_void;
        use std::sync::OnceLock;
        use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE, HWND};
        use windows::Win32::Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
            TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
        };
        use windows::Win32::System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        use windows_core::HRESULT;

        struct HandleDrop(HANDLE);
        impl Drop for HandleDrop {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = CloseHandle(self.0);
                    }
                }
            }
        }

        fn token_integrity_rid(process: HANDLE) -> Result<u32, windows_core::Error> {
            let mut token = HANDLE::default();
            unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }?;
            let _tok_guard = HandleDrop(token);
            let mut needed = 0u32;
            let _ =
                unsafe { GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed) };
            if needed == 0 || needed > 1024 {
                return Ok(0x2000);
            }
            let mut buf = vec![0u8; needed as usize];
            unsafe {
                GetTokenInformation(
                    token,
                    TokenIntegrityLevel,
                    Some(buf.as_mut_ptr().cast()),
                    needed,
                    &mut needed,
                )
            }?;
            let label = unsafe { &*(buf.as_ptr() as *const TOKEN_MANDATORY_LABEL) };
            let sid = label.Label.Sid;
            if sid.0.is_null() {
                return Ok(0x2000);
            }
            let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
            if count_ptr.is_null() {
                return Ok(0x2000);
            }
            let count = unsafe { *count_ptr };
            if count == 0 {
                return Ok(0x2000);
            }
            let rid_ptr = unsafe { GetSidSubAuthority(sid, u32::from(count - 1)) };
            if rid_ptr.is_null() {
                return Ok(0x2000);
            }
            Ok(unsafe { *rid_ptr })
        }

        static SELF_INTEGRITY_RID: OnceLock<u32> = OnceLock::new();
        let self_rid = *SELF_INTEGRITY_RID
            .get_or_init(|| token_integrity_rid(unsafe { GetCurrentProcess() }).unwrap_or(0x2000));

        let handle = HWND(hwnd as *mut c_void);
        let mut pid = 0u32;
        let _ = unsafe { GetWindowThreadProcessId(handle, Some(&mut pid)) };
        if pid == 0 {
            return false;
        }
        let proc_handle =
            match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
                Ok(h) => h,
                Err(err) => {
                    return err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0);
                }
            };
        let _proc_guard = HandleDrop(proc_handle);
        match token_integrity_rid(proc_handle) {
            Ok(target_rid) => target_rid > self_rid,
            Err(err) => err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_ratio_parses_compact_colon_fullwidth_and_rejects_invalid() {
        let r21 = WindowSplitRatio::parse("21").expect("21");
        assert_eq!(r21.weights(), &[2, 1]);
        assert_eq!(r21.label(), "2:1");
        assert_eq!(r21.percentages(), vec![67, 33]);
        assert_eq!(r21.reversed().weights(), &[1, 2]);

        assert_eq!(WindowSplitRatio::parse("12").unwrap().weights(), &[1, 2]);
        assert_eq!(WindowSplitRatio::parse("73").unwrap().weights(), &[7, 3]);
        assert_eq!(
            WindowSplitRatio::parse("121").unwrap().weights(),
            &[1, 2, 1]
        );
        assert_eq!(WindowSplitRatio::parse("2:1").unwrap().weights(), &[2, 1]);
        assert_eq!(
            WindowSplitRatio::parse("70:30").unwrap().weights(),
            &[70, 30]
        );
        assert_eq!(
            WindowSplitRatio::parse("70：30").unwrap().weights(),
            &[70, 30]
        );
        assert_eq!(
            WindowSplitRatio::parse("1:2:1").unwrap().weights(),
            &[1, 2, 1]
        );
        assert_eq!(
            WindowSplitRatio::parse("1:2:1").unwrap().percentages(),
            vec![25, 50, 25]
        );

        assert!(WindowSplitRatio::parse("95:5").is_none());
        assert!(WindowSplitRatio::parse("1/2").is_none());
        assert!(WindowSplitRatio::parse("12345").is_none());
        assert!(WindowSplitRatio::parse("70:").is_none());
        assert!(WindowSplitRatio::parse(":30").is_none());
        assert!(WindowSplitRatio::parse("70::30").is_none());
        assert!(WindowSplitRatio::parse("0:1").is_none());
    }

    #[test]
    fn parse_window_query_matches_verbs_ratios_and_keywords() {
        let all = parse_window_query("win", false);
        assert!(!all.is_empty());
        assert_eq!(all[0].command, WindowCommand::AutoTile);

        let zh = parse_window_query("分屏", true);
        assert!(!zh.is_empty());
        assert_eq!(zh[0].command, WindowCommand::AutoTile);
        assert_eq!(zh[0].title, "智能自动分屏");

        let ratio = parse_window_query("win 21", false);
        assert_eq!(ratio.len(), 2);
        assert_eq!(
            ratio[0].command,
            WindowCommand::AutoTileRatio(WindowSplitRatio::parse("2:1").unwrap())
        );
        assert_eq!(
            ratio[1].command,
            WindowCommand::AutoTileRatio(WindowSplitRatio::parse("1:2").unwrap())
        );

        let ratio_colon = parse_window_query("win 70:30", true);
        assert_eq!(ratio_colon.len(), 2);
        assert_eq!(ratio_colon[0].command.id(), "window:auto-tile-70-30");

        assert_eq!(
            parse_window_query("win left", false)[0].command,
            WindowCommand::LeftHalf
        );
        assert_eq!(
            parse_window_query("win max", false)[0].command,
            WindowCommand::Maximize
        );
        assert_eq!(
            parse_window_query("win restore", false)[0].command,
            WindowCommand::Restore
        );

        assert!(parse_window_query("window.rs", false).is_empty());
        assert!(parse_window_query("hello world", false).is_empty());
    }

    #[test]
    fn layout_planner_placements_auto_tile_and_reflow_with_min_width() {
        let display = DisplayWorkArea {
            monitor: RectPx::new(0, 0, 1920, 1080),
            work_area: RectPx::new(0, 0, 1920, 1040),
            is_primary: true,
        };
        let secondary = DisplayWorkArea {
            monitor: RectPx::new(1920, 0, 3840, 1080),
            work_area: RectPx::new(1920, 0, 3840, 1040),
            is_primary: false,
        };
        let planner = WindowLayoutPlanner::new(vec![display, secondary]);
        let current = RectPx::new(100, 100, 900, 700);

        assert_eq!(
            planner.placement(&WindowCommand::LeftHalf, &current, None),
            Some(RectPx::new(0, 0, 960, 1040))
        );
        assert_eq!(
            planner.placement(&WindowCommand::RightHalf, &current, None),
            Some(RectPx::new(960, 0, 1920, 1040))
        );
        assert_eq!(
            planner.placement(&WindowCommand::Maximize, &current, None),
            Some(RectPx::new(0, 0, 1920, 1040))
        );
        assert_eq!(
            planner.placement(&WindowCommand::NextDisplay, &current, None),
            Some(RectPx::new(2020, 100, 2820, 700))
        );

        let ratio = WindowSplitRatio::parse("2:1").unwrap();
        let layout = planner
            .auto_tile_layout(2, 0, Some(&ratio))
            .expect("2-pane weighted layout");
        let cells = layout.cells();
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[1].left - cells[0].right, DEFAULT_GAP_PX);
        assert!(cells[0].width() > cells[1].width());

        // Pass-2 reflow when pane 1 enforces a 700px minimum width (larger than its ~632px slot).
        let reflowed = planner
            .reflow(
                &layout,
                &[(cells[0].width(), 1024), (700, 1024)],
                &display.work_area,
            )
            .expect("reflow triggered");
        assert_eq!(reflowed.len(), 2);
        assert_eq!(reflowed[1].width(), 700);
        assert!(reflowed[0].width() >= DEFAULT_MIN_WIDTH);
        assert_eq!(reflowed[1].left - reflowed[0].right, DEFAULT_GAP_PX);
        assert!(reflowed[1].right <= display.work_area.right);
    }

    struct MockWindowPlatform {
        displays: Vec<DisplayWorkArea>,
        windows: HashMap<isize, RectPx>,
        order: Vec<isize>,
        elevated: HashSet<isize>,
        failing: HashSet<isize>,
        min_widths: HashMap<isize, i32>,
        foreground: Option<isize>,
    }

    impl WindowPlatform for MockWindowPlatform {
        fn displays(&self) -> Result<Vec<DisplayWorkArea>> {
            Ok(self.displays.clone())
        }

        fn visible_windows(&self, launcher_hwnd: Option<isize>) -> Result<Vec<(isize, RectPx)>> {
            Ok(self
                .order
                .iter()
                .filter(|h| Some(**h) != launcher_hwnd)
                .filter_map(|h| self.windows.get(h).map(|r| (*h, *r)))
                .collect())
        }

        fn window_rect(&self, hwnd: isize) -> Option<RectPx> {
            self.windows.get(&hwnd).copied()
        }

        fn set_window_rect(&mut self, hwnd: isize, target: &RectPx) -> SetBoundsStatus {
            if self.elevated.contains(&hwnd) {
                return SetBoundsStatus::AccessDenied;
            }
            if self.failing.contains(&hwnd) {
                return SetBoundsStatus::Failed;
            }
            let min_w = self.min_widths.get(&hwnd).copied().unwrap_or(100);
            let enforced_w = target.width().max(min_w);
            let actual = RectPx::from_xywh(target.left, target.top, enforced_w, target.height());
            self.windows.insert(hwnd, actual);
            SetBoundsStatus::Applied
        }

        fn foreground_window(&self) -> Option<isize> {
            self.foreground
        }

        fn is_window_elevated(&self, hwnd: isize) -> bool {
            self.elevated.contains(&hwnd)
        }
    }

    #[test]
    fn controller_restore_stack_and_graceful_uipi_skip() {
        let display = DisplayWorkArea {
            monitor: RectPx::new(0, 0, 1920, 1080),
            work_area: RectPx::new(0, 0, 1920, 1040),
            is_primary: true,
        };
        let orig_1 = RectPx::new(80, 60, 880, 660);
        let orig_2 = RectPx::new(200, 120, 1000, 720);
        let orig_elevated = RectPx::new(300, 150, 1100, 750);

        let mut platform = MockWindowPlatform {
            displays: vec![display],
            windows: HashMap::from([(101, orig_1), (102, orig_2), (999, orig_elevated)]),
            order: vec![101, 999, 102],
            elevated: HashSet::from([999]),
            failing: HashSet::from([888]),
            min_widths: HashMap::new(),
            foreground: Some(101),
        };
        platform.windows.insert(888, RectPx::new(0, 0, 400, 300));
        assert!(
            WindowController::new()
                .execute_with_backend(
                    &mut platform,
                    &WindowCommand::LeftHalf,
                    Some(888),
                    Some(777),
                    false,
                )
                .is_err()
        );
        platform.windows.remove(&888);

        let mut controller = WindowController::new();

        // Single move pushes restore history, then restore pops back to exact original frame.
        let r1 = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::LeftHalf,
                Some(101),
                Some(777),
                false,
            )
            .expect("left half");
        assert_eq!(r1.moved_count, 1);
        assert_eq!(platform.windows[&101], RectPx::new(0, 0, 960, 1040));

        let r_rest = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::Restore,
                Some(101),
                Some(777),
                false,
            )
            .expect("restore single");
        assert_eq!(r_rest.restored_count, 1);
        assert_eq!(platform.windows[&101], orig_1);

        // Elevated window triggers UIPI skip count instead of failing.
        let r_elev = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::LeftHalf,
                Some(999),
                Some(777),
                false,
            )
            .expect("elevated window skips gracefully");
        assert_eq!(r_elev.moved_count, 0);
        assert_eq!(r_elev.skipped_elevated, 1);

        // Localized Chinese UIPI & error messages.
        let r_elev_zh = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::LeftHalf,
                Some(999),
                Some(777),
                true,
            )
            .expect("elevated zh skips gracefully");
        assert!(
            r_elev_zh
                .message
                .as_deref()
                .is_some_and(|m| m.contains("UIPI 保护"))
        );
        let err_zh = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::Restore,
                Some(101),
                Some(777),
                true,
            )
            .unwrap_err()
            .to_string();
        assert!(err_zh.contains("没有可恢复的窗口尺寸记录"), "{err_zh}");

        // Auto-tile across mixed normal + elevated windows succeeds for normal windows and counts skipped elevated.
        let r_tile = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::AutoTile,
                Some(101),
                Some(777),
                false,
            )
            .expect("auto-tile skips elevated");
        assert_eq!(r_tile.moved_count, 2);
        assert_eq!(r_tile.skipped_elevated, 1);

        // Batch restore returns moved windows to their original frames.
        let r_batch_rest = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::Restore,
                Some(101),
                Some(777),
                false,
            )
            .expect("batch restore");
        assert_eq!(r_batch_rest.restored_count, 2);
        assert_eq!(platform.windows[&101], orig_1);
        assert_eq!(platform.windows[&102], orig_2);
    }

    #[test]
    fn parse_window_query_swap_rotate_and_chinese_aliases() {
        for (query, expected) in [
            ("win swap", WindowCommand::Swap),
            ("win rotate", WindowCommand::Rotate),
            ("win cycle", WindowCommand::Rotate),
            ("win rotate-ccw", WindowCommand::RotateCcw),
            ("win 互换", WindowCommand::Swap),
            ("win 轮换", WindowCommand::Rotate),
            ("win 逆时针轮换", WindowCommand::RotateCcw),
            ("窗口 互换", WindowCommand::Swap),
            ("分屏 轮换", WindowCommand::Rotate),
            ("窗口 逆时针轮换", WindowCommand::RotateCcw),
        ] {
            let matches = parse_window_query(query, true);
            assert!(
                !matches.is_empty(),
                "query `{query}` should match window command"
            );
            assert_eq!(
                matches[0].command, expected,
                "query `{query}` top hit should be {expected:?}, got {:?}",
                matches[0]
            );
        }
        assert!(
            parse_window_query("互换双窗", true).is_empty(),
            "unprefixed normal query must not hijack local file search"
        );
    }

    #[test]
    fn swap_and_rotate_windows_preserve_ratios_skip_elevated_and_push_restore_stack() {
        let display = DisplayWorkArea {
            monitor: RectPx::new(0, 0, 1920, 1080),
            work_area: RectPx::new(0, 0, 1920, 1040),
            is_primary: true,
        };
        let left_two_thirds = RectPx::new(0, 0, 1276, 1040);
        let right_one_third = RectPx::new(1284, 0, 1920, 1040);
        let elevated_rect = RectPx::new(200, 200, 900, 700);

        let mut platform = MockWindowPlatform {
            displays: vec![display],
            windows: HashMap::from([
                (101, left_two_thirds),
                (102, right_one_third),
                (999, elevated_rect),
            ]),
            order: vec![999, 101, 102],
            elevated: HashSet::from([999]),
            failing: HashSet::new(),
            min_widths: HashMap::new(),
            foreground: Some(101),
        };
        let mut controller = WindowController::new();

        // 1. Swap preserves the 2:1 split ratio on the left (102 takes left 2/3, 101 takes right 1/3)
        //    and strictly skips UIPI-elevated window 999 without touching it.
        let r_swap = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::Swap,
                Some(101),
                Some(777),
                false,
            )
            .expect("swap 2 eligible windows");
        assert_eq!(r_swap.moved_count, 2);
        assert_eq!(r_swap.skipped_elevated, 1);
        assert_eq!(platform.windows[&999], elevated_rect);
        assert_eq!(platform.windows[&102].left, 0);
        assert_eq!(platform.windows[&102].width(), left_two_thirds.width());
        assert_eq!(platform.windows[&101].right, 1920);
        assert_eq!(platform.windows[&101].width(), right_one_third.width());

        // Restore undoes the swap back to exact original frames.
        let r_undo = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::Restore,
                Some(101),
                Some(777),
                false,
            )
            .expect("restore swap");
        assert_eq!(r_undo.restored_count, 2);
        assert_eq!(platform.windows[&101], left_two_thirds);
        assert_eq!(platform.windows[&102], right_one_third);

        // 2. 3-window clockwise & counter-clockwise rotation (Left, Top-Right, Bottom-Right).
        let slot_left = RectPx::new(0, 0, 956, 1040);
        let slot_tr = RectPx::new(964, 0, 1920, 516);
        let slot_br = RectPx::new(964, 524, 1920, 1040);
        platform.windows.insert(101, slot_left);
        platform.windows.insert(102, slot_tr);
        platform.windows.insert(103, slot_br);
        platform.order = vec![101, 102, 103];
        platform.elevated.clear();

        let r_cw = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::Rotate,
                Some(101),
                Some(777),
                false,
            )
            .expect("rotate clockwise");
        assert_eq!(r_cw.moved_count, 3);
        // Clockwise: Left(101) -> Top-Right, Top-Right(102) -> Bottom-Right, Bottom-Right(103) -> Left.
        assert_eq!(platform.windows[&101], slot_tr);
        assert_eq!(platform.windows[&102], slot_br);
        assert_eq!(platform.windows[&103], slot_left);

        let r_ccw = controller
            .execute_with_backend(
                &mut platform,
                &WindowCommand::RotateCcw,
                Some(101),
                Some(777),
                false,
            )
            .expect("rotate counter-clockwise");
        assert_eq!(r_ccw.moved_count, 3);
        assert_eq!(platform.windows[&101], slot_left);
        assert_eq!(platform.windows[&102], slot_tr);
        assert_eq!(platform.windows[&103], slot_br);
    }
}
