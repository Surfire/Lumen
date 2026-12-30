//! Non-activating Win32 clipboard copy/paste feedback HUD, async system chime, and multi-write debouncer.
//!
//! Security & UX invariants:
//! - Never steals foreground focus (`WS_POPUP`, `WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED` + `SWP_NOACTIVATE`), preserving target focus during `Ctrl+V` auto-paste.
//! - Displays ONLY localized short status text (`已复制` / `Copied` or `已粘贴` / `Pasted`) — never raw clipboard contents (zero shoulder-surfing leak).
//! - Coalesces rapid multi-write `WM_CLIPBOARDUPDATE` bursts within 400ms via [`ClipboardFeedbackDebouncer`] while allowing deliberate re-copies after 400ms or distinct actions/keys.
//! - Never spawns windows or plays audio under `#[cfg(test)]`.

/// Default coalescing window (in milliseconds) suppressing duplicate feedback from multi-write
/// Windows apps that emit 2–3 `WM_CLIPBOARDUPDATE` events for a single `Ctrl+C`.
pub const DEFAULT_FEEDBACK_DEBOUNCE_MS: u64 = 400;

/// Duration (in milliseconds) before the bottom-right feedback capsule auto-hides.
pub const HUD_AUTO_HIDE_MS: u32 = 1_200;

/// Logical DIP inset from the active monitor's `rcWork` bottom-right corner.
pub const HUD_INSET_DIP: i32 = 20;

const HUD_HEIGHT_DIP: i32 = 36;
const HUD_MIN_WIDTH_DIP: i32 = 96;
const HUD_MAX_WIDTH_DIP: i32 = 260;
const HUD_TEXT_LEFT_DIP: i32 = 34;
const HUD_PADDING_RIGHT_DIP: i32 = 16;
const HUD_ICON_CENTER_X_DIP: i32 = 20;

/// User-visible clipboard feedback action kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardFeedbackAction {
    Copied,
    Pasted,
}

/// Pure cross-platform debouncer coalescing duplicate `(action, key)` feedback bursts within
/// a short window (`400ms` by default).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFeedbackDebouncer {
    window_ms: u64,
    last_action: Option<ClipboardFeedbackAction>,
    last_key: String,
    last_emitted_ms: Option<u64>,
}

impl Default for ClipboardFeedbackDebouncer {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardFeedbackDebouncer {
    /// Creates a debouncer with the standard `400ms` coalescing window.
    pub const fn new() -> Self {
        Self::with_window_ms(DEFAULT_FEEDBACK_DEBOUNCE_MS)
    }

    /// Creates a debouncer with a custom coalescing window in milliseconds.
    pub const fn with_window_ms(window_ms: u64) -> Self {
        Self {
            window_ms,
            last_action: None,
            last_key: String::new(),
            last_emitted_ms: None,
        }
    }

    /// Returns `true` when feedback should be emitted for `(action, key)` at `now_ms`,
    /// or `false` if an identical `(action, key)` already emitted within `window_ms`.
    pub fn should_emit(&mut self, action: ClipboardFeedbackAction, key: &str, now_ms: u64) -> bool {
        if self.last_action == Some(action)
            && self.last_key == key
            && let Some(prev_ms) = self.last_emitted_ms
            && now_ms >= prev_ms
            && now_ms - prev_ms < self.window_ms
        {
            return false;
        }
        self.last_action = Some(action);
        self.last_key.clear();
        self.last_key.push_str(key);
        self.last_emitted_ms = Some(now_ms);
        true
    }
}

/// Computes a non-reversible FNV-1a 64-bit deduplication key for copied text so raw clipboard
/// contents are never retained in [`ClipboardFeedbackDebouncer`].
pub fn feedback_key_for_text(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in text.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("text:{hash:016x}:{}", text.len())
}

/// Resolves the localized short status label (`已复制`/`Copied` or `已粘贴`/`Pasted`)
/// via `crate::i18n::t` with built-in CJK/English fallbacks.
pub fn localized_feedback_label(locale: &str, action: ClipboardFeedbackAction) -> &'static str {
    let key = match action {
        ClipboardFeedbackAction::Copied => "clipboard.feedback.copied",
        ClipboardFeedbackAction::Pasted => "clipboard.feedback.pasted",
    };
    let resolved = crate::i18n::t(locale, key);
    if !resolved.is_empty() && resolved != key {
        return resolved;
    }
    match (crate::i18n::AppLocale::from_locale_str(locale), action) {
        (crate::i18n::AppLocale::ZhHans, ClipboardFeedbackAction::Copied) => "已复制",
        (crate::i18n::AppLocale::ZhHans, ClipboardFeedbackAction::Pasted) => "已粘贴",
        (crate::i18n::AppLocale::ZhHant, ClipboardFeedbackAction::Copied) => "已複製",
        (crate::i18n::AppLocale::ZhHant, ClipboardFeedbackAction::Pasted) => "已貼上",
        (_, ClipboardFeedbackAction::Copied) => "Copied",
        (_, ClipboardFeedbackAction::Pasted) => "Pasted",
    }
}

/// Sanitizes a HUD status label to a single short line (`<= 24` chars, no control characters),
/// falling back to [`localized_feedback_label`] if empty.
pub fn sanitize_status_label(label: &str, locale: &str, action: ClipboardFeedbackAction) -> String {
    let cleaned: String = label
        .chars()
        .filter(|c| !c.is_control())
        .take(24)
        .collect::<String>()
        .trim()
        .to_string();
    if cleaned.is_empty() || cleaned.starts_with("clipboard.feedback.") {
        localized_feedback_label(locale, action).to_string()
    } else {
        cleaned
    }
}

/// Scales logical DIPs into physical pixels at `dpi` (base `96` DPI).
#[inline]
pub fn scale_dip(dip: i32, dpi: u32) -> i32 {
    let eff = i64::from(dpi.max(96));
    let raw = i64::from(dip) * eff;
    if raw >= 0 {
        ((raw + 48) / 96) as i32
    } else {
        ((raw - 48) / 96) as i32
    }
}

/// Computes physical `(width, height, text_x)` for the capsule from measured `text_width_px` at `dpi`.
pub fn compute_capsule_dimensions(text_width_px: i32, dpi: u32) -> (i32, i32, i32) {
    let height = scale_dip(HUD_HEIGHT_DIP, dpi).max(24);
    let min_w = scale_dip(HUD_MIN_WIDTH_DIP, dpi);
    let max_w = scale_dip(HUD_MAX_WIDTH_DIP, dpi).max(min_w);
    let text_x = scale_dip(HUD_TEXT_LEFT_DIP, dpi);
    let pad_right = scale_dip(HUD_PADDING_RIGHT_DIP, dpi);
    let width = (text_x + text_width_px.max(0) + pad_right).clamp(min_w, max_w);
    (width, height, text_x)
}

/// Computes the physical `(x, y)` origin placing a `(width, height)` capsule in the bottom-right
/// corner of `work_area` (`(left, top, right, bottom)`) with a `20px` DPI-scaled inset.
pub fn compute_hud_bottom_right_origin(
    work_area: (i32, i32, i32, i32),
    size: (i32, i32),
    dpi: u32,
) -> (i32, i32) {
    let (left, top, right, bottom) = work_area;
    let (width, height) = (size.0.max(1), size.1.max(1));
    let inset = scale_dip(HUD_INSET_DIP, dpi);
    let max_x = (right - width).max(left);
    let max_y = (bottom - height).max(top);
    let x = (right - width - inset).clamp(left, max_x);
    let y = (bottom - height - inset).clamp(top, max_y);
    (x, y)
}

#[inline]
fn distance_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 1e-6 {
        ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = px - (ax + t * vx);
    let dy = py - (ay + t * vy);
    dx.hypot(dy)
}

/// Composites an anti-aliased rounded capsule, subtle 1px border, checkmark accent stroke, and
/// GDI white-on-black text coverage mask in-place into premultiplied 32-bit BGRA for `UpdateLayeredWindow`.
pub fn composite_capsule_argb(width: u32, height: u32, dpi: u32, dark_mode: bool, bgra: &mut [u8]) {
    let expected_len = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || bgra.len() < expected_len {
        return;
    }

    let (fill_rgb, fill_alpha, border_rgb, border_alpha, text_rgb, icon_rgb) = if dark_mode {
        (
            [28.0_f32, 28.0, 32.0],
            0.94_f32,
            [255.0_f32, 255.0, 255.0],
            0.16_f32,
            [250.0_f32, 250.0, 250.0],
            [52.0_f32, 211.0, 153.0],
        )
    } else {
        (
            [250.0_f32, 248.0, 245.0],
            0.96_f32,
            [24.0_f32, 24.0, 27.0],
            0.13_f32,
            [24.0_f32, 24.0, 27.0],
            [16.0_f32, 185.0, 129.0],
        )
    };

    let w_f = width as f32;
    let h_f = height as f32;
    let cx = w_f * 0.5;
    let cy = h_f * 0.5;
    let hx = (w_f * 0.5 - 0.5).max(0.5);
    let hy = (h_f * 0.5 - 0.5).max(0.5);
    let radius = hy.min(hx);
    let seg_x = (hx - radius).max(0.0);

    let scale = (dpi.max(96) as f32) / 96.0;
    let border_px = scale.clamp(1.0, 2.5);

    let icon_cx = scale_dip(HUD_ICON_CENTER_X_DIP, dpi) as f32;
    let icon_cy = cy;
    let p0 = (icon_cx - 4.2 * scale, icon_cy + 0.2 * scale);
    let p1 = (icon_cx - 1.2 * scale, icon_cy + 3.2 * scale);
    let p2 = (icon_cx + 4.8 * scale, icon_cy - 3.0 * scale);
    let stroke_half = 0.95 * scale;

    let w_usize = width as usize;
    for (idx, px) in bgra[..expected_len]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        let x = (idx % w_usize) as f32 + 0.5;
        let y = (idx / w_usize) as f32 + 0.5;

        let qx = (x - cx).abs() - seg_x;
        let qy = (y - cy).abs();
        let outside = qx.max(0.0).hypot(qy.max(0.0));
        let inside = qx.max(qy).min(0.0);
        let sd = outside + inside - radius;

        let outer_cov = (0.5 - sd).clamp(0.0, 1.0);
        if outer_cov <= 0.0 {
            px.copy_from_slice(&[0, 0, 0, 0]);
            continue;
        }

        let text_cov = f32::from(px[0].max(px[1]).max(px[2])) / 255.0;

        let inner_cov = (0.5 - (sd + border_px)).clamp(0.0, 1.0);
        let border_mix = (1.0 - inner_cov) * border_alpha;
        let mut r = fill_rgb[0] * (1.0 - border_mix) + border_rgb[0] * border_mix;
        let mut g = fill_rgb[1] * (1.0 - border_mix) + border_rgb[1] * border_mix;
        let mut b = fill_rgb[2] * (1.0 - border_mix) + border_rgb[2] * border_mix;
        let mut alpha = fill_alpha + (1.0 - fill_alpha) * border_mix;

        let d_check = distance_to_segment(x, y, p0.0, p0.1, p1.0, p1.1)
            .min(distance_to_segment(x, y, p1.0, p1.1, p2.0, p2.1));
        let check_cov = (stroke_half + 0.5 - d_check).clamp(0.0, 1.0);
        if check_cov > 0.0 {
            r = r * (1.0 - check_cov) + icon_rgb[0] * check_cov;
            g = g * (1.0 - check_cov) + icon_rgb[1] * check_cov;
            b = b * (1.0 - check_cov) + icon_rgb[2] * check_cov;
            alpha = alpha + (1.0 - alpha) * check_cov;
        }

        if text_cov > 0.0 {
            r = r * (1.0 - text_cov) + text_rgb[0] * text_cov;
            g = g * (1.0 - text_cov) + text_rgb[1] * text_cov;
            b = b * (1.0 - text_cov) + text_rgb[2] * text_cov;
            alpha = alpha + (1.0 - alpha) * text_cov;
        }

        let final_a = (alpha * outer_cov).clamp(0.0, 1.0);
        let a_byte = (final_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        let premul = |channel: f32| -> u8 {
            ((channel * final_a + 0.5).clamp(0.0, 255.0) as u8).min(a_byte)
        };
        px[0] = premul(b);
        px[1] = premul(g);
        px[2] = premul(r);
        px[3] = a_byte;
    }
}

/// Reusable non-activating clipboard copy/paste feedback controller (Win32 layered HUD + async sound).
pub struct FeedbackHud {
    debouncer: ClipboardFeedbackDebouncer,
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(test)]
    recorded_events: Vec<(ClipboardFeedbackAction, String, bool, bool)>,
}

impl Default for FeedbackHud {
    fn default() -> Self {
        Self::new()
    }
}

impl FeedbackHud {
    /// Creates an idle feedback controller without allocating any Win32 window until first use.
    pub const fn new() -> Self {
        Self {
            debouncer: ClipboardFeedbackDebouncer::new(),
            #[cfg(windows)]
            hwnd: 0,
            #[cfg(test)]
            recorded_events: Vec::new(),
        }
    }

    /// Triggers debounced audio and/or bottom-right HUD feedback using the canonical localized status label.
    #[allow(clippy::too_many_arguments)]
    pub fn trigger(
        &mut self,
        action: ClipboardFeedbackAction,
        dedup_key: &str,
        locale: &str,
        dark_mode: bool,
        play_sound: bool,
        show_hud: bool,
        now_ms: u64,
    ) -> bool {
        let label = localized_feedback_label(locale, action);
        self.trigger_with_label(
            action, dedup_key, label, locale, dark_mode, play_sound, show_hud, now_ms,
        )
    }

    /// Triggers debounced audio and/or bottom-right HUD feedback with an explicit localized status label.
    ///
    /// Returns `true` when feedback was emitted, or `false` when both toggles are off or the event
    /// was coalesced within the `400ms` debounce window.
    #[allow(clippy::too_many_arguments)]
    pub fn trigger_with_label(
        &mut self,
        action: ClipboardFeedbackAction,
        dedup_key: &str,
        label: &str,
        locale: &str,
        dark_mode: bool,
        play_sound: bool,
        show_hud: bool,
        now_ms: u64,
    ) -> bool {
        if !play_sound && !show_hud {
            return false;
        }
        if !self.debouncer.should_emit(action, dedup_key, now_ms) {
            return false;
        }
        let safe_label = sanitize_status_label(label, locale, action);

        #[cfg(test)]
        {
            let _ = dark_mode;
            self.recorded_events
                .push((action, safe_label.clone(), play_sound, show_hud));
        }

        #[cfg(windows)]
        if !cfg!(test) {
            if play_sound {
                win32_hud::play_feedback_sound();
            }
            if show_hud {
                win32_hud::present_hud(&mut self.hwnd, &safe_label, dark_mode);
            }
        }

        #[cfg(not(windows))]
        {
            let _ = (safe_label, dark_mode);
        }

        true
    }

    /// Destroys the reusable Win32 popup window if created.
    pub fn close_and_destroy(&mut self) {
        #[cfg(windows)]
        if !cfg!(test) {
            win32_hud::destroy_hud(&mut self.hwnd);
        }
    }
}

impl Drop for FeedbackHud {
    fn drop(&mut self) {
        self.close_and_destroy();
    }
}

#[cfg(windows)]
mod win32_hud {
    use super::{
        HUD_AUTO_HIDE_MS, composite_capsule_argb, compute_capsule_dimensions,
        compute_hud_bottom_right_origin, scale_dip,
    };
    use std::mem::size_of;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{
        COLORREF, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
        BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
        DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, FW_SEMIBOLD, GdiFlush, GetDC,
        GetMonitorInfoW, GetTextExtentPoint32W, HBITMAP, HDC, HFONT, HGDIOBJ,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, OUT_DEFAULT_PRECIS, ReleaseDC,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
    };
    use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, HWND_TOPMOST, IDC_ARROW,
        IsWindow, KillTimer, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE,
        SWP_SHOWWINDOW, SetTimer, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow,
        WM_MOUSEACTIVATE, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::{Error, HRESULT, PCWSTR, w};

    const HUD_CLASS_NAME: PCWSTR = w!("LumenWinClipboardFeedbackHud");
    const HUD_HIDE_TIMER_ID: usize = 0x4C68;

    struct DcGuard(HDC);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }

    struct ScreenDcGuard(HDC);
    impl Drop for ScreenDcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = ReleaseDC(None, self.0);
                }
            }
        }
    }

    struct SelectedGuard {
        hdc: HDC,
        prev: HGDIOBJ,
        owned: HGDIOBJ,
    }
    impl Drop for SelectedGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.prev.is_invalid() {
                    let _ = SelectObject(self.hdc, self.prev);
                }
                if !self.owned.is_invalid() {
                    let _ = DeleteObject(self.owned);
                }
            }
        }
    }

    unsafe extern "system" fn hud_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_TIMER if wparam.0 == HUD_HIDE_TIMER_ID => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), HUD_HIDE_TIMER_ID);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    fn ensure_hud_class(hinstance: HINSTANCE) -> bool {
        static CLASS_REG: OnceLock<std::result::Result<(), u32>> = OnceLock::new();
        CLASS_REG
            .get_or_init(|| {
                let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
                let cls = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(hud_wnd_proc),
                    hInstance: hinstance,
                    hCursor: cursor,
                    lpszClassName: HUD_CLASS_NAME,
                    ..Default::default()
                };
                if unsafe { RegisterClassExW(&cls) } == 0 {
                    let err = Error::from_thread();
                    if err.code() != HRESULT::from_win32(ERROR_CLASS_ALREADY_EXISTS.0) {
                        return Err(err.code().0 as u32);
                    }
                }
                Ok(())
            })
            .is_ok()
    }

    fn ensure_hud_hwnd(hwnd_slot: &mut isize) -> Option<HWND> {
        if *hwnd_slot != 0 {
            let existing = HWND(*hwnd_slot as *mut core::ffi::c_void);
            if unsafe { IsWindow(Some(existing)).as_bool() } {
                return Some(existing);
            }
            *hwnd_slot = 0;
        }
        let hmodule = unsafe { GetModuleHandleW(None).ok()? };
        let hinstance: HINSTANCE = hmodule.into();
        if !ensure_hud_class(hinstance) {
            return None;
        }
        let ex_style =
            WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;
        let created = unsafe {
            CreateWindowExW(
                ex_style,
                HUD_CLASS_NAME,
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinstance),
                None,
            )
            .ok()?
        };
        if created.0.is_null() {
            return None;
        }
        *hwnd_slot = created.0 as isize;
        Some(created)
    }

    fn active_monitor_work_area_and_dpi() -> ((i32, i32, i32, i32), u32) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            )
        } else {
            (0, 0, 1920, 1080)
        };
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
            .is_ok()
            && dpi_x >= 96
        {
            dpi_x
        } else {
            96
        };
        (work, dpi)
    }

    pub fn play_feedback_sound() {
        unsafe {
            let _ = PlaySoundW(
                w!("SystemAsterisk"),
                None,
                SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }

    pub fn present_hud(hwnd_slot: &mut isize, label: &str, dark_mode: bool) {
        let Some(hwnd) = ensure_hud_hwnd(hwnd_slot) else {
            return;
        };
        let (work_area, dpi) = active_monitor_work_area_and_dpi();

        let mem_dc = DcGuard(unsafe { CreateCompatibleDC(None) });
        if mem_dc.0.is_invalid() {
            return;
        }

        let font_height = -scale_dip(14, dpi);
        let font: HFONT = unsafe {
            CreateFontW(
                font_height,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            )
        };
        let prev_font = if !font.is_invalid() {
            unsafe { SelectObject(mem_dc.0, HGDIOBJ::from(font)) }
        } else {
            HGDIOBJ::default()
        };
        let _font_guard = SelectedGuard {
            hdc: mem_dc.0,
            prev: prev_font,
            owned: HGDIOBJ::from(font),
        };

        let wide: Vec<u16> = label.encode_utf16().collect();
        let mut text_size = SIZE::default();
        if !wide.is_empty() {
            unsafe {
                let _ = GetTextExtentPoint32W(mem_dc.0, &wide, &mut text_size);
            }
        }

        let (width, height, text_x) = compute_capsule_dimensions(text_size.cx, dpi);

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits_ptr: *mut core::ffi::c_void = core::ptr::null_mut();
        let Ok(hbm): windows::core::Result<HBITMAP> = (unsafe {
            CreateDIBSection(Some(mem_dc.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        }) else {
            return;
        };
        if bits_ptr.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ::from(hbm));
            }
            return;
        }
        let prev_bm = unsafe { SelectObject(mem_dc.0, HGDIOBJ::from(hbm)) };
        let _bm_guard = SelectedGuard {
            hdc: mem_dc.0,
            prev: prev_bm,
            owned: HGDIOBJ::from(hbm),
        };

        let byte_len = (width as usize) * (height as usize) * 4;
        let bgra = unsafe { std::slice::from_raw_parts_mut(bits_ptr.cast::<u8>(), byte_len) };
        bgra.fill(0);

        if !wide.is_empty() {
            let text_y = ((height - text_size.cy) / 2).max(0);
            unsafe {
                let _ = SetBkMode(mem_dc.0, TRANSPARENT);
                let _ = SetTextColor(mem_dc.0, COLORREF(0x00FF_FFFF));
                let _ = TextOutW(mem_dc.0, text_x, text_y, &wide);
                let _ = GdiFlush();
            }
        }

        composite_capsule_argb(width as u32, height as u32, dpi, dark_mode, bgra);

        let (dst_x, dst_y) = compute_hud_bottom_right_origin(work_area, (width, height), dpi);
        let pt_dst = POINT { x: dst_x, y: dst_y };
        let pt_src = POINT { x: 0, y: 0 };
        let size = SIZE {
            cx: width,
            cy: height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        let screen_dc = ScreenDcGuard(unsafe { GetDC(None) });
        let updated = unsafe {
            UpdateLayeredWindow(
                hwnd,
                (!screen_dc.0.is_invalid()).then_some(screen_dc.0),
                Some(&pt_dst),
                Some(&size),
                Some(mem_dc.0),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok()
        };
        if !updated {
            return;
        }

        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                dst_x,
                dst_y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = KillTimer(Some(hwnd), HUD_HIDE_TIMER_ID);
            let _ = SetTimer(Some(hwnd), HUD_HIDE_TIMER_ID, HUD_AUTO_HIDE_MS, None);
        }
    }

    pub fn destroy_hud(hwnd_slot: &mut isize) {
        let raw = *hwnd_slot;
        *hwnd_slot = 0;
        if raw != 0 {
            let hwnd = HWND(raw as *mut core::ffi::c_void);
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = KillTimer(Some(hwnd), HUD_HIDE_TIMER_ID);
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debouncer_coalesces_400ms_multi_write_burst_and_allows_recopy_or_distinct_events() {
        let mut debouncer = ClipboardFeedbackDebouncer::default();

        // Multi-write burst for single Ctrl+C (3 WM_CLIPBOARDUPDATE events within < 400ms):
        assert!(debouncer.should_emit(ClipboardFeedbackAction::Copied, "clip-1", 1_000));
        assert!(!debouncer.should_emit(ClipboardFeedbackAction::Copied, "clip-1", 1_120));
        assert!(!debouncer.should_emit(ClipboardFeedbackAction::Copied, "clip-1", 1_399));

        // Deliberate re-copy >= 400ms later emits again:
        assert!(debouncer.should_emit(ClipboardFeedbackAction::Copied, "clip-1", 1_401));

        // Different key within 400ms emits immediately:
        assert!(debouncer.should_emit(ClipboardFeedbackAction::Copied, "clip-2", 1_500));

        // Different action (Copied -> Pasted) on same key within 400ms emits immediately:
        assert!(debouncer.should_emit(ClipboardFeedbackAction::Pasted, "clip-2", 1_550));
        assert!(!debouncer.should_emit(ClipboardFeedbackAction::Pasted, "clip-2", 1_700));
    }

    #[test]
    fn localized_labels_and_sanitizer_never_expose_raw_clipboard_content() {
        assert_eq!(
            localized_feedback_label("zh-CN", ClipboardFeedbackAction::Copied),
            "已复制"
        );
        assert_eq!(
            localized_feedback_label("zh-Hans", ClipboardFeedbackAction::Pasted),
            "已粘贴"
        );
        assert_eq!(
            localized_feedback_label("en-US", ClipboardFeedbackAction::Copied),
            "Copied"
        );
        assert_eq!(
            localized_feedback_label("en", ClipboardFeedbackAction::Pasted),
            "Pasted"
        );

        // Unresolved i18n key or control-character input falls back to safe localized status text.
        assert_eq!(
            sanitize_status_label(
                "clipboard.feedback.copied",
                "zh-CN",
                ClipboardFeedbackAction::Copied
            ),
            "已复制"
        );
        assert_eq!(
            sanitize_status_label("\n\r\t", "en-US", ClipboardFeedbackAction::Pasted),
            "Pasted"
        );

        // Text dedup key hashes raw secrets instead of storing plaintext.
        let secret = "sk-live-super-secret-token-123456";
        let key = feedback_key_for_text(secret);
        assert!(!key.contains(secret));
        assert_eq!(key, feedback_key_for_text(secret));
    }

    #[test]
    fn bottom_right_origin_scales_20px_inset_across_dpi_and_negative_monitors() {
        // 100% DPI (96): 20px inset from (0, 0, 1920, 1040) for (110, 36) capsule -> (1790, 984).
        assert_eq!(
            compute_hud_bottom_right_origin((0, 0, 1920, 1040), (110, 36), 96),
            (1790, 984)
        );
        // 150% DPI (144): 20 DIP = 30 physical px inset.
        assert_eq!(
            compute_hud_bottom_right_origin((0, 0, 2880, 1560), (165, 54), 144),
            (2880 - 165 - 30, 1560 - 54 - 30)
        );
        // Secondary monitor with negative coordinates (-1920, -200, 0, 880) at 200% DPI (192 -> 40px inset).
        assert_eq!(
            compute_hud_bottom_right_origin((-1920, -200, 0, 880), (220, 72), 192),
            (-220 - 40, 880 - 72 - 40)
        );
        assert_eq!(compute_capsule_dimensions(48, 96), (98, 36, 34));
    }

    #[test]
    fn composite_capsule_argb_produces_valid_premultiplied_alpha_and_transparent_corners() {
        let (w, h) = (120u32, 36u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        // Simulate a white GDI glyph pixel inside the text region.
        let glyph_idx = ((18 * w + 60) * 4) as usize;
        bgra[glyph_idx] = 255;
        bgra[glyph_idx + 1] = 255;
        bgra[glyph_idx + 2] = 255;

        composite_capsule_argb(w, h, 96, true, &mut bgra);

        // Outer corner (0, 0) must be completely transparent outside the rounded pill.
        assert_eq!(&bgra[0..4], &[0, 0, 0, 0]);
        // Every pixel must satisfy premultiplied alpha invariant (B <= A, G <= A, R <= A).
        for px in bgra.as_chunks::<4>().0 {
            assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
        }
        // Glyph pixel in dark mode renders bright high-opacity text.
        assert_eq!(bgra[glyph_idx + 3], 255);
        assert!(bgra[glyph_idx + 2] >= 240);
    }

    #[test]
    fn feedback_hud_stub_honors_independent_toggles_and_debouncer_without_win32_side_effects() {
        let mut hud = FeedbackHud::new();
        // Both toggles off -> does not emit or consume debounce slot.
        assert!(!hud.trigger(
            ClipboardFeedbackAction::Copied,
            "clip-1",
            "zh-CN",
            true,
            false,
            false,
            1_000,
        ));
        assert!(hud.recorded_events.is_empty());

        // Sound off, HUD on -> emits once, coalesces duplicate < 400ms.
        assert!(hud.trigger(
            ClipboardFeedbackAction::Copied,
            "clip-1",
            "zh-CN",
            true,
            false,
            true,
            1_000,
        ));
        assert!(!hud.trigger(
            ClipboardFeedbackAction::Copied,
            "clip-1",
            "zh-CN",
            true,
            false,
            true,
            1_200,
        ));
        // Sound on, HUD off for Paste -> emits immediately.
        assert!(hud.trigger(
            ClipboardFeedbackAction::Pasted,
            "clip-1",
            "en-US",
            false,
            true,
            false,
            1_250,
        ));

        assert_eq!(
            hud.recorded_events,
            vec![
                (
                    ClipboardFeedbackAction::Copied,
                    "已复制".to_string(),
                    false,
                    true
                ),
                (
                    ClipboardFeedbackAction::Pasted,
                    "Pasted".to_string(),
                    true,
                    false
                ),
            ]
        );
    }
}
