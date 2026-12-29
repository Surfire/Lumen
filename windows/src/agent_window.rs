//! Native Win32 lazy WebView2 host for Lumen's persistent AI Assistant window
//! plus native `WinHTTP` HTTPS streaming transport for `lumen::agent`.

use crate::protocol::HostToUi;
use crate::webview::UI_ORIGIN;
use crate::winhttp::{RedirectPolicy, WinHttpRequest, WinHttpTimeouts, send_request_stream};
use anyhow::{Result, ensure};
use lumen::agent::provider::{HttpStreamOutcome, HttpStreamRequest, HttpTransport};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

pub use crate::winhttp::parse_https_url;

#[cfg(windows)]
use crate::{preview::PreviewResourceRegistry, protocol::UiToHost};
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use std::sync::{Arc, Mutex, mpsc::Sender};

/// Registered Win32 window class name for Lumen's persistent AI Assistant window.
pub const LUMEN_AGENT_CLASS: &str = "LumenWinAgent";

const MAX_PENDING_MESSAGES: usize = 128;

#[cfg_attr(not(windows), allow(dead_code))]
const AGENT_LOGICAL_WIDTH: i32 = 940;
#[cfg_attr(not(windows), allow(dead_code))]
const AGENT_LOGICAL_HEIGHT: i32 = 680;
#[cfg_attr(not(windows), allow(dead_code))]
const AGENT_MIN_WIDTH: i32 = 680;
#[cfg_attr(not(windows), allow(dead_code))]
const AGENT_MIN_HEIGHT: i32 = 480;

/// Isolated virtual-origin URL for `agent.html`.
pub fn agent_url() -> String {
    format!("{UI_ORIGIN}/agent.html")
}

/// Native Windows HTTPS streaming transport backed by unified [`crate::winhttp`]
/// (automatically honors Windows system proxy, PAC, Windows Cert Store, and immediate
/// handle-close cancellation abort).
#[derive(Default)]
pub struct WinHttpAgentTransport;

impl WinHttpAgentTransport {
    #[allow(clippy::too_many_arguments)]
    fn send_stream_with_method(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        timeout_secs: u64,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<(u16, Option<String>, bool)> {
        let (host, port, path) = parse_https_url(url)?;
        let timeout_ms = (timeout_secs.clamp(10, 300) * 1000) as i32;
        let win_req = WinHttpRequest {
            method,
            host: &host,
            port,
            path: &path,
            is_https: true,
            user_agent: "Lumen-Agent/0.10",
            headers,
            body: (!body.is_empty()).then_some(body),
            timeouts: WinHttpTimeouts {
                resolve_ms: 5_000,
                connect_ms: 10_000,
                send_ms: 15_000,
                receive_ms: timeout_ms,
            },
            streaming_receive_ms: None,
            redirect_policy: RedirectPolicy::Disallow,
            allow_loopback_http: false,
        };
        let meta = send_request_stream(
            &win_req,
            cancel,
            |meta| {
                ensure!(
                    !(300..400).contains(&meta.status),
                    "provider returned HTTP redirect ({}); configure final URL directly",
                    meta.status
                );
                Ok(())
            },
            |chunk| on_chunk(chunk),
        )?;
        Ok((meta.status, meta.content_type, meta.cancelled))
    }
}

impl lumen_net::HttpTransport for WinHttpAgentTransport {
    fn post_stream(
        &self,
        req: &lumen_net::HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<lumen_net::HttpStreamOutcome> {
        let (status, content_type, cancelled) = self.send_stream_with_method(
            req.method.as_str(),
            &req.url,
            &req.headers,
            &req.body,
            req.timeout_secs,
            cancel,
            on_chunk,
        )?;
        if cancelled {
            return Ok(lumen_net::HttpStreamOutcome {
                status: 0,
                content_type: None,
                error_body: None,
            });
        }
        Ok(lumen_net::HttpStreamOutcome {
            status,
            content_type,
            error_body: None,
        })
    }
}

impl HttpTransport for WinHttpAgentTransport {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        let (status, content_type, cancelled) = self.send_stream_with_method(
            lumen_net::HttpMethod::Post.as_str(),
            &req.url,
            &req.headers,
            &req.body,
            req.timeout_secs,
            cancel,
            on_chunk,
        )?;
        if cancelled {
            return Ok(HttpStreamOutcome {
                status: 0,
                content_type: None,
            });
        }
        Ok(HttpStreamOutcome {
            status,
            content_type,
        })
    }
}

#[cfg(windows)]
struct HostWakeupChannel {
    owner_hwnd: isize,
    notify_msg: u32,
    inbound_tx: Sender<UiToHost>,
}

#[cfg(windows)]
static HOST_WAKEUP_CHANNEL: std::sync::OnceLock<Mutex<Option<HostWakeupChannel>>> =
    std::sync::OnceLock::new();

#[cfg(windows)]
fn register_host_wakeup(owner_hwnd: isize, notify_msg: u32, inbound_tx: Sender<UiToHost>) {
    let slot = HOST_WAKEUP_CHANNEL.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = slot.lock() {
        *guard = Some(HostWakeupChannel {
            owner_hwnd,
            notify_msg,
            inbound_tx,
        });
    }
}

/// Wakes the main Win32 UI thread to drain completed background replies queued on `HostCore`.
pub(crate) fn notify_async_reply_ready() {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

        if let Some(slot) = HOST_WAKEUP_CHANNEL.get()
            && let Ok(guard) = slot.lock()
            && let Some(ch) = guard.as_ref()
            && ch.inbound_tx.send(UiToHost::PollAsyncResults).is_ok()
            && ch.owner_hwnd != 0
        {
            let hwnd = HWND(ch.owner_hwnd as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), ch.notify_msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

#[derive(Default)]
struct AgentWindowInner {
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
    big_icon: Cell<isize>,
    #[cfg(windows)]
    small_icon: Cell<isize>,
    dark_mode: Cell<bool>,
    backdrop_active: Cell<bool>,
    ready: Cell<bool>,
    pending_messages: RefCell<Vec<HostToUi>>,
    title: RefCell<String>,
    active_runs: RefCell<BTreeSet<String>>,
}

/// Host-side UI action derived from an incoming serialized `lumen::agent::types::AgentEvent`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentEventAction {
    /// True when the event is `approval_required` and requires surfacing a hidden/minimized AI window.
    pub requires_foreground_approval: bool,
    /// Optional session ID carried by the approval prompt.
    pub session_id: Option<String>,
}

#[cfg(windows)]
impl Drop for AgentWindowInner {
    fn drop(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON};
        for raw in [self.big_icon.replace(0), self.small_icon.replace(0)] {
            if raw != 0 {
                unsafe {
                    let _ = DestroyIcon(HICON(raw as *mut core::ffi::c_void));
                }
            }
        }
    }
}

/// Lazy-initialized, resizable Win32 + WebView2 host for Lumen AI Assistant.
/// Hides on `WM_CLOSE` so active agent runs / package installs continue undisturbed,
/// and queues outbound `HostToUi` messages until `agent_window_ready` arrives.
#[derive(Default)]
pub struct AgentWindow {
    inner: Rc<AgentWindowInner>,
}

impl AgentWindow {
    pub fn new() -> Self {
        Self::default()
    }

    /// Configures the host message posted when the Agent window hides on `WM_CLOSE`.
    pub fn set_aux_hidden_msg(&self, msg: u32) {
        self.inner.aux_hidden_msg.set(msg);
    }

    /// Returns whether the lazy Agent WebView2 controller is currently resident.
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

    /// Returns `true` when the Agent window is hidden with no active runs and no pending UI queue.
    pub fn can_release_webview_if_hidden(&self) -> bool {
        !self.is_visible()
            && self.should_suspend_on_hide()
            && self.inner.pending_messages.borrow().is_empty()
    }

    /// Releases the Agent WebView2 controller and window if hidden, idle, and drained.
    pub fn release_webview_if_idle_hidden(&self) -> bool {
        if self.can_release_webview_if_hidden() && self.has_webview() {
            self.close_and_destroy();
            return true;
        }
        false
    }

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

    pub fn is_minimized(&self) -> bool {
        #[cfg(windows)]
        {
            self.hwnd().is_some_and(|h| unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsIconic(h).as_bool()
            })
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub fn is_ready(&self) -> bool {
        self.inner.ready.get()
    }

    /// Returns `true` when at least one Agent run is currently active in this window.
    pub fn has_active_run(&self) -> bool {
        !self.inner.active_runs.borrow().is_empty()
    }

    /// Marks `run_id` as actively executing so hiding the window will NOT call `TrySuspend`.
    pub fn mark_run_started(&self, run_id: &str) {
        let trimmed = run_id.trim();
        if !trimmed.is_empty() {
            self.inner
                .active_runs
                .borrow_mut()
                .insert(trimmed.to_string());
        }
    }

    /// Updates active run tracking from a serialized `AgentEvent` JSON payload and returns
    /// whether the host must surface the window for an interactive approval prompt.
    pub fn note_agent_event(&self, event_json: &str) -> AgentEventAction {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(event_json) else {
            return AgentEventAction::default();
        };
        let ev_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
        let run_id = val
            .get("run_id")
            .and_then(|v| v.as_str())
            .or_else(|| {
                val.get("prompt")
                    .and_then(|p| p.get("run_id"))
                    .and_then(|v| v.as_str())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match ev_type {
            "run_started" | "escalated_to_window" | "tool_start" | "approval_required" => {
                if let Some(id) = run_id {
                    self.inner.active_runs.borrow_mut().insert(id.to_string());
                }
            }
            "turn_done" | "error" => {
                if let Some(id) = run_id {
                    self.inner.active_runs.borrow_mut().remove(id);
                }
            }
            _ => {}
        }

        if ev_type == "approval_required" {
            let session_id = val
                .get("prompt")
                .and_then(|p| p.get("session_id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            AgentEventAction {
                requires_foreground_approval: true,
                session_id,
            }
        } else {
            AgentEventAction::default()
        }
    }

    /// Returns `true` when hiding or idling the Agent window is allowed to call `TrySuspend`.
    /// Active runs MUST skip `TrySuspend` so streaming JS and approval prompts never freeze.
    pub fn should_suspend_on_hide(&self) -> bool {
        !self.has_active_run()
    }

    pub fn backdrop_active(&self) -> bool {
        self.inner.backdrop_active.get()
    }

    pub fn set_dark_mode(&self, dark_mode: bool) {
        self.inner.dark_mode.set(dark_mode);
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd() {
            let active = crate::settings_window::apply_window_theme_and_corners(hwnd, dark_mode);
            self.inner.backdrop_active.set(active);
            if let Ok(guard) = self.inner.webview.try_borrow()
                && let Some(wv) = guard.as_ref()
            {
                wv.set_background_mode(active, dark_mode);
            }
        }
    }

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

    /// Sends `msg` immediately when `agent.js` has announced readiness, or queues it in FIFO order
    /// until [`Self::mark_ready`] flushes it (preventing `approval_required` drop on first launch).
    pub fn send_to_ui(&self, msg: &HostToUi) {
        if !self.inner.ready.get() {
            let mut queue = self.inner.pending_messages.borrow_mut();
            if queue.len() >= MAX_PENDING_MESSAGES {
                queue.remove(0);
            }
            queue.push(msg.clone());
            return;
        }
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

    /// Marks the Agent WebView as ready and flushes any queued `HostToUi` messages in FIFO order.
    pub fn mark_ready(&self) -> Vec<HostToUi> {
        self.inner.ready.set(true);
        let pending: Vec<HostToUi> = self.inner.pending_messages.borrow_mut().drain(..).collect();
        #[cfg(windows)]
        if let Ok(guard) = self.inner.webview.try_borrow()
            && let Some(wv) = guard.as_ref()
        {
            for msg in &pending {
                let _ = wv.post_message(msg);
            }
        }
        pending
    }

    /// Suspends the hidden Agent WebView2 to release renderer memory while idle.
    /// Skipped whenever an Agent run is active so JS execution and approval IPC never freeze.
    pub fn suspend_if_hidden(&self) -> bool {
        if !self.should_suspend_on_hide() {
            return false;
        }
        #[cfg(windows)]
        if !self.is_visible()
            && let Ok(guard) = self.inner.webview.try_borrow()
            && let Some(wv) = guard.as_ref()
        {
            let _ = wv.set_low_memory_target();
            let _ = wv.try_suspend();
            return true;
        }
        false
    }

    /// Explicitly closes the Agent WebView2 controller and destroys its Win32 `HWND` before
    /// `OleUninitialize` runs during shell shutdown. Safe and idempotent to call multiple times.
    pub fn close_and_destroy(&self) {
        self.inner.active_runs.borrow_mut().clear();
        self.inner.ready.set(false);
        self.inner.pending_messages.borrow_mut().clear();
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
            for raw_icon in [
                self.inner.big_icon.replace(0),
                self.inner.small_icon.replace(0),
            ] {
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

    #[cfg(windows)]
    pub fn hwnd(&self) -> Option<windows::Win32::Foundation::HWND> {
        let raw = self.inner.hwnd.get();
        (raw != 0).then_some(windows::Win32::Foundation::HWND(
            raw as *mut core::ffi::c_void,
        ))
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &self,
        owner: Option<windows::Win32::Foundation::HWND>,
        user_data_dir: &Path,
        shared_env: Option<&crate::webview::SharedWebViewEnvironment>,
        registry: Arc<Mutex<PreviewResourceRegistry>>,
        inbound_tx: Sender<UiToHost>,
        notify_msg: u32,
        dark_mode: bool,
    ) -> Result<()> {
        windows_impl::show_agent_window(
            &self.inner,
            owner,
            user_data_dir,
            shared_env,
            registry,
            inbound_tx,
            notify_msg,
            dark_mode,
        )
    }
}

/// Opens a visible Windows Terminal (or fallback PowerShell) window in `cwd` after copying `command`
/// so elevated/interactive tasks stay 100% transparent to the user.
pub fn launch_terminal_handoff(command: &str, cwd: Option<&str>) -> Result<()> {
    let full = match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(dir) => format!(
            "Set-Location -LiteralPath '{}'; {}",
            dir.replace('\'', "''"),
            command
        ),
        None => command.to_owned(),
    };
    ensure!(!full.trim().is_empty(), "empty terminal handoff command");
    #[cfg(windows)]
    {
        let _ = crate::clipboard::write_clipboard_text_with_seq(&full);
        let mut wt = std::process::Command::new("wt.exe");
        if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
            wt.args(["-d", dir]);
        }
        if wt.spawn().is_err() {
            let mut ps = std::process::Command::new("powershell.exe");
            ps.arg("-NoExit");
            if let Some(dir) = cwd.map(str::trim).filter(|s| !s.is_empty()) {
                ps.current_dir(dir);
            }
            let _ = ps.spawn();
        }
    }
    Ok(())
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use crate::icons::load_embedded_app_icon;
    use anyhow::Context;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BLACK_BRUSH, BeginPaint, EndPaint, FillRect, GetStockObject, HBRUSH, HDC,
        MONITOR_DEFAULTTONEAREST, MonitorFromWindow, PAINTSTRUCT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect,
        GetWindowLongPtrW, ICON_BIG, ICON_SMALL, IDC_ARROW, IsIconic, IsWindowVisible, IsZoomed,
        LoadCursorW, MINMAXINFO, PostMessageW, RegisterClassExW, SPI_SETWORKAREA, SW_HIDE,
        SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED,
        WM_ERASEBKGND, WM_GETMINMAXINFO, WM_MOVE, WM_PAINT, WM_SETFOCUS, WM_SETICON,
        WM_SETTINGCHANGE, WM_SIZE, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_APPWINDOW,
        WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{HSTRING, PCWSTR};

    static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

    fn position_for_owner(hwnd: HWND, owner: HWND) {
        let (_, (left, top, right, bottom), dpi) = crate::shell::window_monitor_info_and_dpi(owner);
        let rect = crate::window_mgmt::centered_rect(
            crate::shell::scale_logical_px(AGENT_LOGICAL_WIDTH, dpi),
            crate::shell::scale_logical_px(AGENT_LOGICAL_HEIGHT, dpi),
            &crate::window_mgmt::RectPx::new(left, top, right, bottom),
        );
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    fn ensure_class_registered() -> Result<()> {
        if CLASS_REGISTERED.get().is_some() {
            return Ok(());
        }
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None)?.into();
            let class_h = HSTRING::from(LUMEN_AGENT_CLASS);
            let app_icon_big = load_embedded_app_icon(false).unwrap_or_default();
            let app_icon_small = load_embedded_app_icon(true).unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(agent_wnd_proc),
                hInstance: hinst,
                hIcon: app_icon_big,
                hIconSm: app_icon_small,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class_h.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        }
        let _ = CLASS_REGISTERED.set(());
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_agent_window(
        inner: &Rc<AgentWindowInner>,
        owner: Option<HWND>,
        user_data_dir: &Path,
        shared_env: Option<&crate::webview::SharedWebViewEnvironment>,
        registry: Arc<Mutex<PreviewResourceRegistry>>,
        inbound_tx: Sender<UiToHost>,
        notify_msg: u32,
        dark_mode: bool,
    ) -> Result<()> {
        inner.dark_mode.set(dark_mode);
        if let Some(o) = owner {
            inner.owner_hwnd.set(o.0 as isize);
        }
        inner.notify_msg.set(notify_msg);
        register_host_wakeup(inner.owner_hwnd.get(), notify_msg, inbound_tx.clone());

        let existing_raw = inner.hwnd.get();
        if existing_raw != 0 {
            let hwnd = HWND(existing_raw as *mut core::ffi::c_void);
            // Preserve a visible window's user placement. A hidden window follows
            // its owner when the launcher is next opened on a different monitor.
            if let Some(anchor) = owner
                && unsafe {
                    !IsWindowVisible(hwnd).as_bool()
                        && !IsZoomed(hwnd).as_bool()
                        && MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST)
                            != MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
                }
            {
                position_for_owner(hwnd, anchor);
            }
            let active = crate::settings_window::apply_window_theme_and_corners(hwnd, dark_mode);
            inner.backdrop_active.set(active);
            if let Ok(guard) = inner.webview.try_borrow()
                && let Some(wv) = guard.as_ref()
            {
                wv.set_background_mode(active, dark_mode);
                let _ = wv.set_normal_memory_target();
                let _ = wv.set_visible(true);
            }
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            if let Ok(guard) = inner.webview.try_borrow()
                && let Some(wv) = guard.as_ref()
            {
                let _ = wv.focus();
            }
            return Ok(());
        }

        ensure_class_registered()?;
        let hinst = unsafe { GetModuleHandleW(None)? };
        let class_h = HSTRING::from(LUMEN_AGENT_CLASS);
        let title_text = {
            let cur = inner.title.borrow();
            if cur.is_empty() {
                "Lumen AI".to_string()
            } else {
                cur.clone()
            }
        };
        let title_h = HSTRING::from(title_text);

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                PCWSTR(class_h.as_ptr()),
                PCWSTR(title_h.as_ptr()),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                100,
                80,
                AGENT_LOGICAL_WIDTH,
                AGENT_LOGICAL_HEIGHT,
                None,
                None,
                Some(hinst.into()),
                None,
            )?
        };
        inner.hwnd.set(hwnd.0 as isize);
        let raw_ptr = Rc::as_ptr(inner) as isize;
        unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_ptr);
        }

        if let Some(big) = load_embedded_app_icon(false) {
            inner.big_icon.set(big.0 as isize);
            unsafe {
                let _ = SendMessageW(
                    hwnd,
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
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(ICON_SMALL as usize)),
                    Some(LPARAM(small.0 as isize)),
                );
            }
        }

        position_for_owner(hwnd, owner.unwrap_or(hwnd));
        let active = crate::settings_window::apply_window_theme_and_corners(hwnd, dark_mode);
        inner.backdrop_active.set(active);

        let host = crate::webview::WebViewHost::create_with_env(
            crate::webview::WebViewConfig {
                parent_hwnd: hwnd,
                user_data_dir: user_data_dir.to_path_buf(),
                initial_url: agent_url(),
                enable_web_messages: true,
                transparent_background: active,
                dark_mode,
                registry,
                inbound_tx,
                notify_msg,
            },
            shared_env,
        )
        .context("create WebView2 for AgentWindow")?;
        *inner.webview.borrow_mut() = Some(host);

        let mut rc = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rc).is_ok() }
            && let Some(wv) = inner.webview.borrow().as_ref()
        {
            let _ = wv.resize((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
            let _ = wv.set_visible(true);
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        if let Some(wv) = inner.webview.borrow().as_ref() {
            let _ = wv.focus();
        }
        Ok(())
    }

    unsafe extern "system" fn agent_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const AgentWindowInner;
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        let inner = unsafe { &*ptr };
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
            WM_SETFOCUS => {
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.focus();
                }
                LRESULT(0)
            }
            WM_SIZE => {
                let width = (lparam.0 & 0xFFFF) as i32;
                let height = ((lparam.0 >> 16) & 0xFFFF) as i32;
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.resize(width.max(1), height.max(1));
                }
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
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE
                if msg == WM_DISPLAYCHANGE || wparam.0 == SPI_SETWORKAREA.0 as usize =>
            {
                crate::shell::fit_current_window(hwnd);
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.notify_parent_window_position_changed();
                }
                LRESULT(0)
            }
            WM_DPICHANGED if lparam.0 != 0 => {
                crate::shell::apply_suggested_rect(hwnd, unsafe { &*(lparam.0 as *const RECT) });
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.sync_parent_geometry(hwnd);
                }
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mmi = lparam.0 as *mut MINMAXINFO;
                if !mmi.is_null() {
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                    unsafe {
                        (*mmi).ptMinTrackSize.x =
                            crate::shell::scale_logical_px(AGENT_MIN_WIDTH, dpi);
                        (*mmi).ptMinTrackSize.y =
                            crate::shell::scale_logical_px(AGENT_MIN_HEIGHT, dpi);
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.set_visible(false);
                    if inner.active_runs.borrow().is_empty() {
                        let _ = wv.set_low_memory_target();
                        let _ = wv.try_suspend();
                    }
                }
                let owner_raw = inner.owner_hwnd.get();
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_https_url_handles_default_and_custom_ports() {
        assert_eq!(
            parse_https_url("https://api.openai.com/v1/chat/completions").unwrap(),
            (
                "api.openai.com".to_string(),
                443,
                "/v1/chat/completions".to_string()
            )
        );
        assert_eq!(
            parse_https_url("https://api.anthropic.com:8443/v1/messages").unwrap(),
            (
                "api.anthropic.com".to_string(),
                8443,
                "/v1/messages".to_string()
            )
        );
        assert!(parse_https_url("http://127.0.0.1:8000/v1").is_err());
    }

    #[test]
    fn agent_window_queues_messages_until_ready_and_flushes_fifo() {
        let win = AgentWindow::new();
        assert!(!win.is_ready());

        let m1 = HostToUi::Toast {
            message: "first".to_string(),
            is_error: false,
        };
        let m2 = HostToUi::Toast {
            message: "approval_required_preserved".to_string(),
            is_error: false,
        };
        win.send_to_ui(&m1);
        win.send_to_ui(&m2);

        let flushed = win.mark_ready();
        assert!(win.is_ready());
        assert_eq!(flushed.len(), 2);
        assert!(matches!(&flushed[0], HostToUi::Toast { message, .. } if message == "first"));
        assert!(
            matches!(&flushed[1], HostToUi::Toast { message, .. } if message == "approval_required_preserved")
        );

        // Once ready, subsequent mark_ready calls return empty and sends go direct (not re-queued).
        win.send_to_ui(&m1);
        assert!(win.mark_ready().is_empty());
    }

    #[test]
    fn agent_window_skips_suspend_during_active_run_and_flags_approval_surface() {
        let win = AgentWindow::new();
        assert!(!win.has_active_run());
        assert!(win.should_suspend_on_hide());

        // Starting a run blocks TrySuspend on hide/idle.
        let started = serde_json::json!({
            "type": "run_started",
            "run_id": "run-1",
            "session_id": "sess-42",
            "mode": "workspace_agent"
        })
        .to_string();
        let action = win.note_agent_event(&started);
        assert!(!action.requires_foreground_approval);
        assert!(win.has_active_run());
        assert!(!win.should_suspend_on_hide());
        assert!(!win.suspend_if_hidden());

        // Receiving approval_required requests bringing a hidden/minimized window to foreground.
        let approval = serde_json::json!({
            "type": "approval_required",
            "prompt": {
                "run_id": "run-1",
                "session_id": "sess-42",
                "tool_call_id": "tc-1",
                "tool_name": "run_command"
            }
        })
        .to_string();
        let approval_action = win.note_agent_event(&approval);
        assert!(approval_action.requires_foreground_approval);
        assert_eq!(approval_action.session_id.as_deref(), Some("sess-42"));
        assert!(win.has_active_run());
        assert!(!win.should_suspend_on_hide());

        // Completing the turn re-enables idle suspend.
        let done = serde_json::json!({
            "type": "turn_done",
            "run_id": "run-1",
            "session_id": "sess-42",
            "answer": "ok",
            "cancelled": false
        })
        .to_string();
        let done_action = win.note_agent_event(&done);
        assert!(!done_action.requires_foreground_approval);
        assert!(!win.has_active_run());
        assert!(win.should_suspend_on_hide());

        // close_and_destroy resets state cleanly even if a run was still tracked.
        win.mark_run_started("run-2");
        assert!(win.has_active_run());
        win.close_and_destroy();
        assert!(!win.has_active_run());
        assert!(!win.is_ready());
    }

    #[test]
    fn empty_run_id_error_preserves_other_active_runs() {
        let win = AgentWindow::new();
        win.note_agent_event(
            &serde_json::json!({
                "type": "run_started",
                "run_id": "run-1",
                "session_id": "sess-1",
                "mode": "workspace_agent"
            })
            .to_string(),
        );
        win.note_agent_event(
            &serde_json::json!({
                "type": "run_started",
                "run_id": "run-2",
                "session_id": "sess-2",
                "mode": "workspace_agent"
            })
            .to_string(),
        );
        assert!(win.has_active_run());
        assert!(!win.should_suspend_on_hide());

        // An error with an empty or missing run_id (e.g. no_provider / start_failed)
        // must NOT strip existing active runs from tracking.
        for err_ev in [
            serde_json::json!({
                "type": "error",
                "run_id": "",
                "code": "no_provider",
                "message": "Configure an AI provider first"
            }),
            serde_json::json!({
                "type": "error",
                "code": "start_failed",
                "message": "Failed to launch new run"
            }),
        ] {
            let action = win.note_agent_event(&err_ev.to_string());
            assert!(!action.requires_foreground_approval);
            assert!(win.has_active_run());
            assert!(!win.should_suspend_on_hide());
        }

        // Finishing run-2 removes only run-2; run-1 still keeps active_runs non-empty.
        win.note_agent_event(
            &serde_json::json!({
                "type": "turn_done",
                "run_id": "run-2",
                "session_id": "sess-2",
                "answer": "done",
                "cancelled": false
            })
            .to_string(),
        );
        assert!(win.has_active_run());
        assert!(!win.should_suspend_on_hide());

        // Finishing run-1 finally empties active_runs and re-enables idle suspend.
        win.note_agent_event(
            &serde_json::json!({
                "type": "error",
                "run_id": "run-1",
                "session_id": "sess-1",
                "code": "cancelled",
                "message": "Cancelled"
            })
            .to_string(),
        );
        assert!(!win.has_active_run());
        assert!(win.should_suspend_on_hide());
    }

    #[test]
    fn agent_window_release_requires_idle_and_drained_message_queue() {
        let win = AgentWindow::new();
        assert!(win.can_release_webview_if_hidden());

        // Active run blocks idle teardown.
        win.mark_run_started("run-release-1");
        assert!(!win.can_release_webview_if_hidden());

        // Pending outbound messages before AgentWindowReady also block teardown.
        win.note_agent_event(
            &serde_json::json!({
                "type": "turn_done",
                "run_id": "run-release-1",
                "session_id": "sess-1",
                "answer": "ok",
                "cancelled": false
            })
            .to_string(),
        );
        assert!(win.can_release_webview_if_hidden());
        win.send_to_ui(&HostToUi::Toast {
            message: "queued".to_string(),
            is_error: false,
        });
        assert!(!win.can_release_webview_if_hidden());

        // Flushing readiness drains the queue and re-enables teardown.
        assert_eq!(win.mark_ready().len(), 1);
        assert!(win.can_release_webview_if_hidden());
    }
}
