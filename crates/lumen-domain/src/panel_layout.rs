//! Single-source-of-truth launcher & clipboard panel layout presets (`#175`).
//!
//! Pure arithmetic with zero UI/OS dependencies so macOS AppKit/SwiftUI,
//! Windows Win32 `PanelGeometry`, and WebView2 CSS/virtual-scroll rows stay
//! synchronized across `Standard` and `Compact` modes and HiDPI displays.

use crate::keybindings::Platform;
use serde::{Deserialize, Serialize};

/// Minimum allowed custom base panel width in logical points/DIPs.
pub const MIN_CUSTOM_PANEL_WIDTH: u16 = 520;
/// Maximum allowed custom base panel width in logical points/DIPs.
pub const MAX_CUSTOM_PANEL_WIDTH: u16 = 820;

/// Maximum share of active monitor visible work-area width/height allowed for the overlay.
pub const WORK_AREA_MAX_WIDTH_PCT: i32 = 92;
pub const WORK_AREA_MAX_HEIGHT_PCT: i32 = 85;

/// Launcher & clipboard visual density preset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelDensity {
    #[default]
    Standard,
    Compact,
}

impl PanelDensity {
    /// Parses `"compact"` or `"standard"` case-insensitively, defaulting to `None` on unknown inputs.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard" | "default" | "normal" => Some(Self::Standard),
            "compact" | "small" | "dense" => Some(Self::Compact),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Compact => "compact",
        }
    }
}

/// Clamps an optional user width override to `[MIN_CUSTOM_PANEL_WIDTH, MAX_CUSTOM_PANEL_WIDTH]`.
pub const fn clamp_custom_width(width: Option<u16>) -> Option<u16> {
    match width {
        Some(0) | None => None,
        Some(w) if w < MIN_CUSTOM_PANEL_WIDTH => Some(MIN_CUSTOM_PANEL_WIDTH),
        Some(w) if w > MAX_CUSTOM_PANEL_WIDTH => Some(MAX_CUSTOM_PANEL_WIDTH),
        Some(w) => Some(w),
    }
}

/// Deterministic logical pixel/point geometry metrics for one platform + density + optional width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelLayoutMetrics {
    pub density: PanelDensity,
    pub custom_width: Option<u16>,
    pub default_width: i32,
    pub preview_width: i32,
    pub clipboard_width: i32,
    pub clipboard_body_height: i32,
    pub clipboard_preview_pane_width: i32,
    pub browser_tabs_width: i32,
    pub browser_tabs_body_height: i32,
    pub header_height: i32,
    pub footer_height: i32,
    pub row_height: i32,
    pub preview_row_height: i32,
    pub clipboard_row_height: i32,
    pub clipboard_image_row_height: i32,
    pub section_header_height: i32,
    pub max_visible_rows: usize,
    pub empty_height: i32,
    pub diagnostic_empty_height: i32,
    pub inline_preview_min_height: i32,
    pub banner_height: i32,
}

impl PanelLayoutMetrics {
    /// Resolves platform-aligned layout metrics for `density` and an optional `custom_width`.
    pub const fn for_platform(
        platform: Platform,
        density: PanelDensity,
        custom_width: Option<u16>,
    ) -> Self {
        let clamped_custom = clamp_custom_width(custom_width);
        match (platform, density) {
            (Platform::Macos, PanelDensity::Standard) => {
                let default_width = match clamped_custom {
                    Some(w) => w as i32,
                    None => 680,
                };
                let preview_width = match clamped_custom {
                    Some(_) => {
                        let candidate = default_width + 280;
                        if candidate < 820 {
                            820
                        } else if candidate > 1040 {
                            1040
                        } else {
                            candidate
                        }
                    }
                    None => 960,
                };
                let clipboard_width = if default_width > 680 {
                    default_width
                } else {
                    680
                };
                let browser_tabs_width = if default_width + 140 > 820 {
                    default_width + 140
                } else {
                    820
                };
                Self {
                    density,
                    custom_width: clamped_custom,
                    default_width,
                    preview_width,
                    clipboard_width,
                    clipboard_body_height: 320,
                    clipboard_preview_pane_width: 330,
                    browser_tabs_width,
                    browser_tabs_body_height: 336,
                    header_height: 56,
                    footer_height: 28,
                    row_height: 44,
                    preview_row_height: 60,
                    clipboard_row_height: 36,
                    clipboard_image_row_height: 42,
                    section_header_height: 26,
                    max_visible_rows: 8,
                    empty_height: 72,
                    diagnostic_empty_height: 76,
                    inline_preview_min_height: 420,
                    banner_height: 34,
                }
            }
            (Platform::Macos, PanelDensity::Compact) => {
                let default_width = match clamped_custom {
                    Some(w) => w as i32,
                    None => 560,
                };
                let preview_width = match clamped_custom {
                    Some(_) => {
                        let candidate = default_width + 220;
                        if candidate < 740 {
                            740
                        } else if candidate > 980 {
                            980
                        } else {
                            candidate
                        }
                    }
                    None => 780,
                };
                let clipboard_width = if default_width > 580 {
                    default_width
                } else {
                    580
                };
                let browser_tabs_width = if default_width + 120 > 680 {
                    default_width + 120
                } else {
                    680
                };
                Self {
                    density,
                    custom_width: clamped_custom,
                    default_width,
                    preview_width,
                    clipboard_width,
                    clipboard_body_height: 260,
                    clipboard_preview_pane_width: 260,
                    browser_tabs_width,
                    browser_tabs_body_height: 280,
                    header_height: 46,
                    footer_height: 24,
                    row_height: 36,
                    preview_row_height: 50,
                    clipboard_row_height: 30,
                    clipboard_image_row_height: 36,
                    section_header_height: 24,
                    max_visible_rows: 6,
                    empty_height: 64,
                    diagnostic_empty_height: 68,
                    inline_preview_min_height: 360,
                    banner_height: 30,
                }
            }
            (Platform::Windows, PanelDensity::Standard) => {
                let default_width = match clamped_custom {
                    Some(w) => w as i32,
                    None => 680,
                };
                let preview_width = match clamped_custom {
                    Some(_) => {
                        let candidate = default_width + 180;
                        if candidate < 780 {
                            780
                        } else if candidate > 1000 {
                            1000
                        } else {
                            candidate
                        }
                    }
                    None => 860,
                };
                let clipboard_width = if default_width > 760 {
                    default_width
                } else {
                    760
                };
                let browser_tabs_width = if default_width > 680 {
                    default_width
                } else {
                    680
                };
                Self {
                    density,
                    custom_width: clamped_custom,
                    default_width,
                    preview_width,
                    clipboard_width,
                    clipboard_body_height: 340,
                    clipboard_preview_pane_width: 360,
                    browser_tabs_width,
                    browser_tabs_body_height: 336,
                    header_height: 56,
                    footer_height: 28,
                    row_height: 44,
                    preview_row_height: 60,
                    clipboard_row_height: 44,
                    clipboard_image_row_height: 48,
                    section_header_height: 26,
                    max_visible_rows: 8,
                    empty_height: 72,
                    diagnostic_empty_height: 76,
                    inline_preview_min_height: 420,
                    banner_height: 34,
                }
            }
            (Platform::Windows, PanelDensity::Compact) => {
                let default_width = match clamped_custom {
                    Some(w) => w as i32,
                    None => 560,
                };
                let preview_width = match clamped_custom {
                    Some(_) => {
                        let candidate = default_width + 200;
                        if candidate < 720 {
                            720
                        } else if candidate > 940 {
                            940
                        } else {
                            candidate
                        }
                    }
                    None => 760,
                };
                let clipboard_width = if default_width > 620 {
                    default_width
                } else {
                    620
                };
                let browser_tabs_width = if default_width > 620 {
                    default_width
                } else {
                    620
                };
                Self {
                    density,
                    custom_width: clamped_custom,
                    default_width,
                    preview_width,
                    clipboard_width,
                    clipboard_body_height: 270,
                    clipboard_preview_pane_width: 280,
                    browser_tabs_width,
                    browser_tabs_body_height: 280,
                    header_height: 46,
                    footer_height: 24,
                    row_height: 36,
                    preview_row_height: 50,
                    clipboard_row_height: 36,
                    clipboard_image_row_height: 38,
                    section_header_height: 24,
                    max_visible_rows: 6,
                    empty_height: 64,
                    diagnostic_empty_height: 68,
                    inline_preview_min_height: 360,
                    banner_height: 30,
                }
            }
        }
    }
}

/// Clamps logical `(width, height)` inside the active monitor visible work area
/// (`<= 92%` width, `<= 85%` height) so 125%–200% Windows HiDPI laptops and small
/// MacBooks never clip empty-state hints or inline previews.
pub fn clamp_to_work_area(
    width: i32,
    height: i32,
    work_width: i32,
    work_height: i32,
) -> (i32, i32) {
    let clamped_w = if work_width > 0 {
        let max_w = ((i64::from(work_width) * i64::from(WORK_AREA_MAX_WIDTH_PCT)) / 100) as i32;
        let floor_w = work_width.min(320);
        width.min(max_w.max(floor_w)).max(1)
    } else {
        width.max(1)
    };
    let clamped_h = if work_height > 0 {
        let max_h = ((i64::from(work_height) * i64::from(WORK_AREA_MAX_HEIGHT_PCT)) / 100) as i32;
        let floor_h = work_height.min(120);
        height.min(max_h.max(floor_h)).max(1)
    } else {
        height.max(1)
    };
    (clamped_w, clamped_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_metrics_preserve_legacy_dimensions() {
        let mac = PanelLayoutMetrics::for_platform(Platform::Macos, PanelDensity::Standard, None);
        assert_eq!(mac.default_width, 680);
        assert_eq!(mac.preview_width, 960);
        assert_eq!(mac.clipboard_width, 680);
        assert_eq!(mac.clipboard_body_height, 320);
        assert_eq!(mac.header_height, 56);
        assert_eq!(mac.footer_height, 28);
        assert_eq!(mac.row_height, 44);
        assert_eq!(mac.preview_row_height, 60);
        assert_eq!(mac.max_visible_rows, 8);
        assert_eq!(mac.empty_height, 72);

        let win = PanelLayoutMetrics::for_platform(Platform::Windows, PanelDensity::Standard, None);
        assert_eq!(win.default_width, 680);
        assert_eq!(win.preview_width, 860);
        assert_eq!(win.clipboard_width, 760);
        assert_eq!(win.clipboard_body_height, 340);
        assert_eq!(win.row_height, 44);
        assert_eq!(win.clipboard_image_row_height, 48);
        assert_eq!(win.max_visible_rows, 8);
    }

    #[test]
    fn compact_metrics_reduce_footprint_while_preserving_empty_hint_room() {
        for platform in [Platform::Macos, Platform::Windows] {
            let std_m = PanelLayoutMetrics::for_platform(platform, PanelDensity::Standard, None);
            let cmp_m = PanelLayoutMetrics::for_platform(platform, PanelDensity::Compact, None);
            assert!(cmp_m.default_width < std_m.default_width);
            assert_eq!(cmp_m.default_width, 560);
            assert!(cmp_m.row_height < std_m.row_height);
            assert_eq!(cmp_m.max_visible_rows, 6);
            assert!(cmp_m.empty_height >= 64);
            assert!(cmp_m.inline_preview_min_height >= 360);
            assert!(cmp_m.clipboard_body_height < std_m.clipboard_body_height);
        }
    }

    #[test]
    fn custom_width_clamps_bounds_and_scales_split_panes() {
        assert_eq!(clamp_custom_width(None), None);
        assert_eq!(clamp_custom_width(Some(0)), None);
        assert_eq!(clamp_custom_width(Some(400)), Some(MIN_CUSTOM_PANEL_WIDTH));
        assert_eq!(clamp_custom_width(Some(600)), Some(600));
        assert_eq!(clamp_custom_width(Some(1200)), Some(MAX_CUSTOM_PANEL_WIDTH));

        let m =
            PanelLayoutMetrics::for_platform(Platform::Windows, PanelDensity::Compact, Some(640));
        assert_eq!(m.default_width, 640);
        assert_eq!(m.clipboard_width, 640);
        assert_eq!(m.preview_width, 840);
    }

    #[test]
    fn work_area_clamping_keeps_hidpi_laptops_within_safe_bounds() {
        // 1920x1080 @ 150% Windows scaling = 1280x720 logical DIP
        let (w150, h150) = clamp_to_work_area(960, 620, 1280, 720);
        assert_eq!(w150, 960);
        assert_eq!(h150, 612); // 85% of 720

        // 1920x1080 @ 200% Windows scaling = 960x540 logical DIP
        let (w200, h200) = clamp_to_work_area(960, 504, 960, 540);
        assert_eq!(w200, 883); // 92% of 960
        assert_eq!(h200, 459); // 85% of 540

        // Invalid zero/negative dimensions never clamp down to 0
        assert_eq!(clamp_to_work_area(560, 320, 0, 0), (560, 320));
    }

    #[test]
    fn density_parse_is_case_insensitive_and_strict() {
        assert_eq!(PanelDensity::parse("compact"), Some(PanelDensity::Compact));
        assert_eq!(
            PanelDensity::parse(" COMPACT "),
            Some(PanelDensity::Compact)
        );
        assert_eq!(
            PanelDensity::parse("standard"),
            Some(PanelDensity::Standard)
        );
        assert_eq!(PanelDensity::parse("unknown"), None);
    }
}
