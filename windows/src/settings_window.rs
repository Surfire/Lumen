//! Native Win32 lazy WebView2 host for the Settings window and COM file/folder pickers.

use crate::protocol::HostToUi;
use crate::webview::UI_ORIGIN;
#[cfg(windows)]
use crate::{preview::PreviewResourceRegistry, protocol::UiToHost};
#[cfg(windows)]
use anyhow::Result;
use std::cell::{Cell, RefCell};
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::rc::Rc;
#[cfg(windows)]
use std::sync::{Arc, Mutex, mpsc::Sender};

/// Registered Win32 window class name for Lumen's native Settings window.
pub const LUMEN_SETTINGS_CLASS: &str = "LumenWinSettings";

#[cfg_attr(not(windows), allow(dead_code))]
const SETTINGS_LOGICAL_WIDTH: i32 = 800;
#[cfg_attr(not(windows), allow(dead_code))]
const SETTINGS_LOGICAL_HEIGHT: i32 = 600;
#[cfg_attr(not(windows), allow(dead_code))]
const SETTINGS_MIN_WIDTH: i32 = 640;
#[cfg_attr(not(windows), allow(dead_code))]
const SETTINGS_MIN_HEIGHT: i32 = 480;

/// Builds the isolated virtual-origin URL for `settings.html` and optional `#tab` fragment.
pub fn settings_url(tab: Option<&str>) -> String {
    match tab.and_then(sanitize_tab_fragment) {
        Some(fragment) => format!("{UI_ORIGIN}/settings.html#{fragment}"),
        None => format!("{UI_ORIGIN}/settings.html"),
    }
}

fn sanitize_tab_fragment(raw: &str) -> Option<&str> {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some(trimmed)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn scale_dip(dip: i32, dpi: u32) -> i32 {
    let effective_dpi = i64::from(dpi.max(96));
    ((i64::from(dip) * effective_dpi + 48) / 96) as i32
}

#[cfg_attr(not(windows), allow(dead_code))]
fn center_rect(work: (i32, i32, i32, i32), size: (i32, i32)) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(1);
    let work_h = (bottom - top).max(1);
    let w = size.0.min(work_w).max(1);
    let h = size.1.min(work_h).max(1);
    let x = left + ((work_w - w) / 2).max(0);
    let y = top + ((work_h - h) / 2).max(0);
    (x, y, w, h)
}

#[derive(Default)]
struct SettingsWindowInner {
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: Cell<isize>,
    #[cfg_attr(not(windows), allow(dead_code))]
    owner_hwnd: Cell<isize>,
    #[cfg_attr(not(windows), allow(dead_code))]
    notify_msg: Cell<u32>,
    #[cfg_attr(not(windows), allow(dead_code))]
    aux_hidden_msg: Cell<u32>,
    #[cfg(windows)]
    webview: RefCell<Option<crate::webview::WebViewHost>>,
    #[cfg(windows)]
    inbound_tx: RefCell<Option<Sender<UiToHost>>>,
    dark_mode: Cell<bool>,
    backdrop_active: Cell<bool>,
    title: RefCell<String>,
    #[cfg(windows)]
    big_icon: Cell<isize>,
    #[cfg(windows)]
    small_icon: Cell<isize>,
}

/// Lazy-initialized, resizable Win32 + WebView2 host for Lumen Settings.
/// Hides on `WM_CLOSE` without destroying the WebView2 instance, and remains open on `WA_INACTIVE`.
#[derive(Default)]
pub struct SettingsWindow {
    inner: Rc<SettingsWindowInner>,
}

impl SettingsWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures the host message posted when the Settings window hides on `WM_CLOSE`.
    pub fn set_aux_hidden_msg(&self, msg: u32) {
        self.inner.aux_hidden_msg.set(msg);
    }

    /// Returns whether the lazy Settings WebView2 controller is currently resident.
    pub fn has_webview(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner
                .webview
                .try_borrow()
                .is_ok_and(|guard| guard.is_some())
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Releases the Settings WebView2 controller and window if currently hidden.
    pub fn release_webview_if_hidden(&self) -> bool {
        if !self.is_visible() && self.has_webview() {
            self.close_and_destroy();
            return true;
        }
        false
    }

    /// Returns whether the Settings window is currently visible on screen.
    pub fn is_visible(&self) -> bool {
        #[cfg(windows)]
        {
            self.hwnd().is_some_and(|h| unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(h).as_bool()
            })
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Returns whether Windows 11 Mica backdrop is currently active on the Settings window.
    pub fn is_backdrop_active(&self) -> bool {
        self.inner.backdrop_active.get()
    }

    /// Updates DWM immersive dark mode and Mica backdrop on the Settings window if already created.
    pub fn set_dark_mode(&self, dark_mode: bool) {
        self.inner.dark_mode.set(dark_mode);
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd() {
            let active = windows_impl::apply_window_theme_and_corners(hwnd, dark_mode);
            self.inner.backdrop_active.set(active);
            if let Ok(guard) = self.inner.webview.try_borrow()
                && let Some(wv) = guard.as_ref()
            {
                wv.set_transparent_background(active);
            }
        }
    }

    /// Updates the native Settings window title if created (and remembers it for initial creation).
    pub fn set_title(&self, title: &str) {
        *self.inner.title.borrow_mut() = title.to_string();
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd() {
            let title_h = windows::core::HSTRING::from(title);
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(hwnd, &title_h);
            }
        }
    }

    /// Sends a `HostToUi` message to the Settings WebView2 instance if initialized.
    pub fn send_to_ui(&self, msg: &HostToUi) {
        #[cfg(windows)]
        if let Ok(guard) = self.inner.webview.try_borrow()
            && let Some(wv) = guard.as_ref()
        {
            let _ = wv.post_message(msg);
        }
        #[cfg(not(windows))]
        {
            let _ = msg;
        }
    }

    /// Returns the native `HWND` when the Settings window has been created.
    #[cfg(windows)]
    pub fn hwnd(&self) -> Option<windows::Win32::Foundation::HWND> {
        let raw = self.inner.hwnd.get();
        (raw != 0).then_some(windows::Win32::Foundation::HWND(
            raw as *mut core::ffi::c_void,
        ))
    }

    /// Creates (on first call) or reveals the Settings window, optionally navigating to `#tab`.
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &self,
        owner: Option<windows::Win32::Foundation::HWND>,
        user_data_dir: &Path,
        registry: Arc<Mutex<PreviewResourceRegistry>>,
        inbound_tx: Sender<UiToHost>,
        notify_msg: u32,
        dark_mode: bool,
        tab: Option<&str>,
    ) -> Result<()> {
        self.show_with_env(
            owner,
            user_data_dir,
            None,
            registry,
            inbound_tx,
            notify_msg,
            dark_mode,
            tab,
        )
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn show_with_env(
        &self,
        owner: Option<windows::Win32::Foundation::HWND>,
        user_data_dir: &Path,
        shared_env: Option<&crate::webview::SharedWebViewEnvironment>,
        registry: Arc<Mutex<PreviewResourceRegistry>>,
        inbound_tx: Sender<UiToHost>,
        notify_msg: u32,
        dark_mode: bool,
        tab: Option<&str>,
    ) -> Result<()> {
        windows_impl::show_settings_window(
            &self.inner,
            owner,
            user_data_dir,
            shared_env,
            registry,
            inbound_tx,
            notify_msg,
            dark_mode,
            tab,
        )
    }

    /// Opens a native Win32 COM folder picker (`IFileOpenDialog` + `FOS_PICKFOLDERS`).
    #[cfg(windows)]
    pub fn pick_folder_dialog(
        owner: Option<windows::Win32::Foundation::HWND>,
        title: &str,
    ) -> Option<PathBuf> {
        windows_impl::open_file_dialog(owner, title, true)
    }

    /// Opens a native Win32 COM file picker (`IFileOpenDialog`).
    #[cfg(windows)]
    pub fn pick_file_dialog(
        owner: Option<windows::Win32::Foundation::HWND>,
        title: &str,
    ) -> Option<PathBuf> {
        windows_impl::open_file_dialog(owner, title, false)
    }
    /// Explicitly closes the Settings WebView2 controller and destroys its Win32 `HWND` before
    /// `OleUninitialize` runs during shell shutdown. Safe and idempotent to call multiple times.
    pub fn close_and_destroy(&self) {
        #[cfg(windows)]
        {
            let wv = self.inner.webview.borrow_mut().take();
            if let Some(mut wv) = wv {
                wv.close();
            }
            let raw = self.inner.hwnd.replace(0);
            if raw != 0 {
                let hwnd = windows::Win32::Foundation::HWND(raw as *mut core::ffi::c_void);
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd);
                }
            }
            for slot in [&self.inner.big_icon, &self.inner.small_icon] {
                let raw_icon = slot.replace(0);
                if raw_icon != 0 {
                    let hicon = windows::Win32::UI::WindowsAndMessaging::HICON(
                        raw_icon as *mut core::ffi::c_void,
                    );
                    if !hicon.is_invalid() {
                        unsafe {
                            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyIcon(hicon);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(windows)]
impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.close_and_destroy();
    }
}

#[cfg(windows)]
pub(crate) use windows_impl::apply_window_theme_and_corners;

#[cfg(windows)]
mod windows_impl {
    use super::{
        SETTINGS_LOGICAL_HEIGHT, SETTINGS_LOGICAL_WIDTH, SETTINGS_MIN_HEIGHT, SETTINGS_MIN_WIDTH,
        SettingsWindowInner, center_rect, scale_dip, settings_url,
    };
    use crate::icons::load_embedded_app_icon;
    use crate::preview::PreviewResourceRegistry;
    use crate::protocol::UiToHost;
    use crate::webview::{WebViewConfig, WebViewHost};
    use anyhow::{Context, Result};
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::sync::mpsc::Sender;
    use std::sync::{Arc, Mutex, OnceLock};
    use windows::Win32::Foundation::{
        ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
        RPC_E_CHANGED_MODE, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::DWMSBT_MAINWINDOW;
    use windows::Win32::Graphics::Gdi::{
        BLACK_BRUSH, BeginPaint, COLOR_WINDOW, EndPaint, FillRect, GetMonitorInfoW, GetStockObject,
        HBRUSH, HDC, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
        PAINTSTRUCT,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect, GetCursorPos,
        GetWindowLongPtrW, ICON_BIG, ICON_SMALL, IDC_ARROW, IsIconic, IsWindowVisible, LoadCursorW,
        MINMAXINFO, PostMessageW, RegisterClassExW, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_MOVE,
        WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFOCUS, WM_SETICON, WM_SIZE, WNDCLASSEXW,
        WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{Error, HRESULT, HSTRING, PWSTR, w};

    const SETTINGS_STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_CLIPCHILDREN.0);
    const SETTINGS_EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(0);

    struct CoInitGuard {
        should_uninit: bool,
    }

    impl CoInitGuard {
        fn enter() -> Option<Self> {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr == S_OK || hr == S_FALSE {
                Some(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self {
                    should_uninit: false,
                })
            } else {
                None
            }
        }
    }

    impl Drop for CoInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct PwstrGuard(PWSTR);

    impl Drop for PwstrGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(Some(self.0.0.cast())) };
            }
        }
    }

    pub fn apply_window_theme_and_corners(hwnd: HWND, dark_mode: bool) -> bool {
        let backdrop_active =
            crate::shell::apply_dwm_window_theme_and_backdrop(hwnd, dark_mode, DWMSBT_MAINWINDOW);
        if unsafe { IsWindowVisible(hwnd).as_bool() } {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
        backdrop_active
    }

    fn ensure_window_class(hinstance: HINSTANCE) -> Result<()> {
        static CLASS_REG: OnceLock<std::result::Result<(), u32>> = OnceLock::new();
        let res = CLASS_REG.get_or_init(|| {
            let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
            let cls = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: hinstance,
                hCursor: cursor,
                hbrBackground: HBRUSH((COLOR_WINDOW.0 as isize + 1) as *mut core::ffi::c_void),
                lpszClassName: w!("LumenWinSettings"),
                ..Default::default()
            };
            if unsafe { RegisterClassExW(&cls) } == 0 {
                let err = Error::from_thread();
                if err.code() != HRESULT::from_win32(ERROR_CLASS_ALREADY_EXISTS.0) {
                    return Err(err.code().0 as u32);
                }
            }
            Ok(())
        });
        if let Err(code) = res {
            anyhow::bail!("RegisterClassExW failed for LumenWinSettings (0x{code:08x})");
        }
        Ok(())
    }

    fn monitor_work_area(owner: Option<HWND>) -> (i32, i32, i32, i32) {
        let monitor = if let Some(owner_hwnd) = owner.filter(|h| !h.0.is_null()) {
            unsafe { MonitorFromWindow(owner_hwnd, MONITOR_DEFAULTTONEAREST) }
        } else {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) }
        };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            )
        } else {
            (0, 0, 1920, 1080)
        }
    }

    fn outer_window_size_for_client(client_w_dip: i32, client_h_dip: i32, dpi: u32) -> (i32, i32) {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: scale_dip(client_w_dip, dpi),
            bottom: scale_dip(client_h_dip, dpi),
        };
        if unsafe {
            AdjustWindowRectExForDpi(&mut rect, SETTINGS_STYLE, false, SETTINGS_EX_STYLE, dpi)
        }
        .is_ok()
        {
            (
                (rect.right - rect.left).max(1),
                (rect.bottom - rect.top).max(1),
            )
        } else {
            (
                scale_dip(client_w_dip, dpi).max(1),
                scale_dip(client_h_dip, dpi).max(1),
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_settings_window(
        inner: &Rc<SettingsWindowInner>,
        owner: Option<HWND>,
        user_data_dir: &Path,
        shared_env: Option<&crate::webview::SharedWebViewEnvironment>,
        registry: Arc<Mutex<PreviewResourceRegistry>>,
        inbound_tx: Sender<UiToHost>,
        notify_msg: u32,
        dark_mode: bool,
        tab: Option<&str>,
    ) -> Result<()> {
        inner.dark_mode.set(dark_mode);
        inner.owner_hwnd.set(owner.map_or(0, |h| h.0 as isize));
        inner.notify_msg.set(notify_msg);
        let url = settings_url(tab);
        let title_h = {
            let stored = inner.title.borrow();
            let text = if stored.is_empty() {
                "Lumen Settings"
            } else {
                stored.as_str()
            };
            HSTRING::from(text)
        };

        let hwnd = if inner.hwnd.get() != 0 {
            let existing = HWND(inner.hwnd.get() as *mut core::ffi::c_void);
            unsafe {
                let _ = SetWindowTextW(existing, &title_h);
            }
            let active = apply_window_theme_and_corners(existing, dark_mode);
            inner.backdrop_active.set(active);
            existing
        } else {
            let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
            ensure_window_class(hinstance)?;

            let initial_dpi = owner
                .filter(|h| !h.0.is_null())
                .map(|h| unsafe { GetDpiForWindow(h) }.max(96))
                .unwrap_or(96);
            let work = monitor_work_area(owner);
            let outer = outer_window_size_for_client(
                SETTINGS_LOGICAL_WIDTH,
                SETTINGS_LOGICAL_HEIGHT,
                initial_dpi,
            );
            let (x, y, w, h) = center_rect(work, outer);

            let raw_ptr = Rc::as_ptr(inner) as *const core::ffi::c_void;
            let created = unsafe {
                CreateWindowExW(
                    SETTINGS_EX_STYLE,
                    w!("LumenWinSettings"),
                    &title_h,
                    SETTINGS_STYLE,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    Some(hinstance),
                    Some(raw_ptr),
                )
            }
            .context("CreateWindowExW failed for LumenWinSettings")?;

            inner.hwnd.set(created.0 as isize);

            if let Some(big) = load_embedded_app_icon(false) {
                inner.big_icon.set(big.0 as isize);
                unsafe {
                    let _ = SendMessageW(
                        created,
                        WM_SETICON,
                        Some(WPARAM(ICON_BIG as usize)),
                        Some(LPARAM(big.0 as isize)),
                    );
                }
            }
            if let Some(small) = load_embedded_app_icon(true) {
                inner.small_icon.set(small.0 as isize);
                unsafe {
                    let _ = SendMessageW(
                        created,
                        WM_SETICON,
                        Some(WPARAM(ICON_SMALL as usize)),
                        Some(LPARAM(small.0 as isize)),
                    );
                }
            }

            let active = apply_window_theme_and_corners(created, dark_mode);
            inner.backdrop_active.set(active);

            let actual_dpi = unsafe { GetDpiForWindow(created) }.max(96);
            if actual_dpi != initial_dpi {
                let adjusted = outer_window_size_for_client(
                    SETTINGS_LOGICAL_WIDTH,
                    SETTINGS_LOGICAL_HEIGHT,
                    actual_dpi,
                );
                let (ax, ay, aw, ah) = center_rect(work, adjusted);
                unsafe {
                    let _ =
                        SetWindowPos(created, None, ax, ay, aw, ah, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            created
        };

        *inner.inbound_tx.borrow_mut() = Some(inbound_tx.clone());
        let needs_create = inner.webview.borrow().is_none();
        if needs_create {
            let host = WebViewHost::create_with_env(
                WebViewConfig {
                    parent_hwnd: hwnd,
                    user_data_dir: user_data_dir.to_path_buf(),
                    initial_url: url,
                    enable_web_messages: true,
                    transparent_background: inner.backdrop_active.get(),
                    registry,
                    inbound_tx,
                    notify_msg,
                },
                shared_env,
            )
            .context("create Settings WebView2 host")?;
            *inner.webview.borrow_mut() = Some(host);
        } else if let Some(wv) = inner.webview.borrow().as_ref() {
            wv.set_transparent_background(inner.backdrop_active.get());
            let _ = wv.set_normal_memory_target();
            if let Some(fragment) = tab.and_then(super::sanitize_tab_fragment) {
                let _ = wv.navigate(&url);
                let _ = wv.post_message(&crate::protocol::HostToUi::FocusSettingsTarget {
                    tab: fragment.to_string(),
                });
            }
        }

        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(hwnd, &mut client);
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(hwnd);
        }

        if let Some(wv) = inner.webview.borrow().as_ref() {
            let _ = wv.resize(client.right.max(1), client.bottom.max(1));
            let _ = wv.set_visible(true);
            let _ = wv.focus();
        }
        Ok(())
    }

    unsafe extern "system" fn settings_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            let ptr = cs.lpCreateParams as *const SettingsWindowInner;
            if !ptr.is_null() {
                unsafe {
                    Rc::increment_strong_count(ptr);
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
                }
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }

        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const SettingsWindowInner;
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }

        if msg == WM_NCDESTROY {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            let inner = unsafe { Rc::from_raw(ptr) };
            inner.hwnd.set(0);
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }

        unsafe { Rc::increment_strong_count(ptr) };
        let inner = unsafe { Rc::from_raw(ptr) };

        match msg {
            WM_ERASEBKGND => {
                if inner.backdrop_active.get() {
                    let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                    let mut rect = RECT::default();
                    unsafe {
                        let _ = GetClientRect(hwnd, &mut rect);
                        let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                        let _ = FillRect(hdc, &rect, black);
                    }
                    return LRESULT(1);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_PAINT => {
                if inner.backdrop_active.get() {
                    let mut ps = PAINTSTRUCT::default();
                    unsafe {
                        let hdc = BeginPaint(hwnd, &mut ps);
                        if !hdc.is_invalid() {
                            let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                            let _ = FillRect(hdc, &ps.rcPaint, black);
                        }
                        let _ = EndPaint(hwnd, &ps);
                    }
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_CLOSE => {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                // Ensure any in-progress hotkey recording hook is released before WebView2 suspends.
                let owner_raw = inner.owner_hwnd.get();
                if let Ok(tx_guard) = inner.inbound_tx.try_borrow()
                    && let Some(tx) = tx_guard.as_ref()
                {
                    let _ = tx.send(UiToHost::SetHotKeyRecording { active: false });
                    let notify_msg = inner.notify_msg.get();
                    if owner_raw != 0 && notify_msg != 0 {
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(owner_raw as *mut core::ffi::c_void)),
                                notify_msg,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.set_visible(false);
                    let _ = wv.set_low_memory_target();
                    let _ = wv.try_suspend();
                }
                let aux_hidden_msg = inner.aux_hidden_msg.get();
                if owner_raw != 0 && aux_hidden_msg != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(owner_raw as *mut core::ffi::c_void)),
                            aux_hidden_msg,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.focus();
                }
                LRESULT(0)
            }
            WM_SIZE => {
                let mut rect = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rect);
                }
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.resize(rect.right.max(1), rect.bottom.max(1));
                }
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                let (min_w, min_h) =
                    outer_window_size_for_client(SETTINGS_MIN_WIDTH, SETTINGS_MIN_HEIGHT, dpi);
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                mmi.ptMinTrackSize.x = min_w;
                mmi.ptMinTrackSize.y = min_h;
                LRESULT(0)
            }
            WM_MOVE => {
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.notify_parent_window_position_changed();
                }
                LRESULT(0)
            }
            WM_DISPLAYCHANGE => {
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.notify_parent_window_position_changed();
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        (suggested.right - suggested.left).max(1),
                        (suggested.bottom - suggested.top).max(1),
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                let mut client = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut client);
                }
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.resize(client.right.max(1), client.bottom.max(1));
                    let _ = wv.notify_parent_window_position_changed();
                }
                LRESULT(0)
            }
            _ => {
                let notify_msg = inner.notify_msg.get();
                if notify_msg != 0 && msg == notify_msg {
                    let owner_raw = inner.owner_hwnd.get();
                    if owner_raw != 0 {
                        let owner_hwnd = HWND(owner_raw as *mut core::ffi::c_void);
                        unsafe {
                            let _ = PostMessageW(Some(owner_hwnd), msg, wparam, lparam);
                        }
                    }
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }

    pub fn open_file_dialog(
        owner: Option<HWND>,
        title: &str,
        pick_folders: bool,
    ) -> Option<PathBuf> {
        let _co = CoInitGuard::enter()?;
        let dialog: IFileOpenDialog =
            unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;

        let mut opts = unsafe { dialog.GetOptions() }.ok()?;
        opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        if pick_folders {
            opts |= FOS_PICKFOLDERS;
        }
        unsafe { dialog.SetOptions(opts) }.ok()?;

        let trimmed_title = title.trim();
        if !trimmed_title.is_empty() {
            let title_h = HSTRING::from(trimmed_title);
            let _ = unsafe { dialog.SetTitle(&title_h) };
        }

        if unsafe { dialog.Show(owner) }.is_err() {
            return None;
        }
        let item = unsafe { dialog.GetResult() }.ok()?;
        let pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        let _pwstr_guard = PwstrGuard(pwstr);
        if pwstr.is_null() {
            return None;
        }
        let path_str = unsafe { pwstr.to_string() }.ok()?;
        if path_str.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(path_str))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::is_allowed_webview_url;

    #[test]
    fn settings_url_uses_allowed_ui_origin_and_sanitizes_tab_fragments() {
        let base = settings_url(None);
        assert_eq!(base, "https://lumen-ui.invalid/settings.html");
        assert!(is_allowed_webview_url(&base));

        let ai = settings_url(Some("ai"));
        assert_eq!(ai, "https://lumen-ui.invalid/settings.html#ai");
        assert!(is_allowed_webview_url(&ai));

        let trimmed = settings_url(Some(" #quick-links_2 "));
        assert_eq!(
            trimmed,
            "https://lumen-ui.invalid/settings.html#quick-links_2"
        );

        // Reject query/path traversal injection in tab fragments.
        assert_eq!(
            settings_url(Some("../secret")),
            "https://lumen-ui.invalid/settings.html"
        );
        assert_eq!(
            settings_url(Some("ai?foo=bar")),
            "https://lumen-ui.invalid/settings.html"
        );
    }

    #[test]
    fn dpi_scaling_and_centering_helpers_handle_high_dpi_and_small_monitors() {
        assert_eq!(scale_dip(800, 96), 800);
        assert_eq!(scale_dip(600, 144), 900);
        assert_eq!(scale_dip(800, 192), 1600);

        assert_eq!(
            center_rect((0, 0, 1920, 1080), (800, 600)),
            (560, 240, 800, 600)
        );
        // Clamp safely when monitor work area is smaller than requested window size.
        assert_eq!(
            center_rect((100, 50, 700, 500), (800, 600)),
            (100, 50, 600, 450)
        );
    }

    #[test]
    fn settings_window_initial_state_is_hidden_and_safe_to_update() {
        assert_eq!(LUMEN_SETTINGS_CLASS, "LumenWinSettings");
        let win = SettingsWindow::new();
        assert!(!win.is_visible());
        assert_eq!(win.inner.owner_hwnd.get(), 0);
        assert_eq!(win.inner.notify_msg.get(), 0);
        win.set_dark_mode(true);
        assert!(win.inner.dark_mode.get());
        win.set_title("Lumen 偏好设置");
        assert_eq!(&*win.inner.title.borrow(), "Lumen 偏好设置");
        win.send_to_ui(&HostToUi::Toast {
            message: "test".to_string(),
            is_error: false,
        });
    }
}
