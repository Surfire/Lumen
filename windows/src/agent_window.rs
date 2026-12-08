//! Native Win32 lazy WebView2 host for Lumen's persistent AI Assistant window
//! plus native `WinHTTP` HTTPS streaming transport for `lumen::agent`.

use crate::protocol::HostToUi;
use crate::webview::UI_ORIGIN;
use anyhow::{Result, ensure};
use lumen::agent::provider::{HttpStreamOutcome, HttpStreamRequest, HttpTransport};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

#[cfg(windows)]
use crate::{preview::PreviewResourceRegistry, protocol::UiToHost};
#[cfg(windows)]
use std::path::Path;
#[cfg(windows)]
use std::sync::{Arc, Mutex, mpsc::Sender};

/// Registered Win32 window class name for Lumen's persistent AI Assistant window.
pub const LUMEN_AGENT_CLASS: &str = "LumenWinAgent";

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

/// Native Windows HTTPS streaming transport backed by Win32 `WinHTTP`
/// (automatically honors Windows system proxy, PAC, and Windows Cert Store).
#[derive(Default)]
pub struct WinHttpAgentTransport;

impl HttpTransport for WinHttpAgentTransport {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        #[cfg(windows)]
        {
            winhttp_post_stream(req, cancel, on_chunk)
        }
        #[cfg(not(windows))]
        {
            let _ = (req, cancel, on_chunk);
            anyhow::bail!("WinHTTP HTTPS transport requires Windows")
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
    #[cfg(windows)]
    webview: RefCell<Option<crate::webview::WebViewHost>>,
    dark_mode: Cell<bool>,
    title: RefCell<String>,
}

/// Lazy-initialized, resizable Win32 + WebView2 host for Lumen AI Assistant.
/// Hides on `WM_CLOSE` so active agent runs / package installs continue undisturbed.
#[derive(Default)]
pub struct AgentWindow {
    inner: Rc<AgentWindowInner>,
}

impl AgentWindow {
    pub fn new() -> Self {
        Self::default()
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

    pub fn set_dark_mode(&self, dark_mode: bool) {
        self.inner.dark_mode.set(dark_mode);
        #[cfg(windows)]
        if let Some(hwnd) = self.hwnd() {
            let _ = crate::settings_window::apply_window_theme_and_corners(hwnd, dark_mode);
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
        registry: Arc<Mutex<PreviewResourceRegistry>>,
        inbound_tx: Sender<UiToHost>,
        notify_msg: u32,
        dark_mode: bool,
    ) -> Result<()> {
        windows_impl::show_agent_window(
            &self.inner,
            owner,
            user_data_dir,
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

/// Parses an `https://host[:port]/path` URL into `(host, port, path)` for WinHTTP.
pub fn parse_https_url(url: &str) -> Result<(String, u16, String)> {
    let rest = url
        .trim()
        .strip_prefix("https://")
        .or_else(|| url.trim().strip_prefix("HTTPS://"))
        .ok_or_else(|| anyhow::anyhow!("WinHTTP transport requires https:// URL"))?;
    let (authority, path_raw) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    ensure!(
        !authority.is_empty() && !authority.contains('@'),
        "invalid HTTPS authority"
    );
    let (host, port) = if let Some(after) = authority.strip_prefix('[') {
        let close = after
            .find(']')
            .ok_or_else(|| anyhow::anyhow!("unclosed IPv6 bracket"))?;
        let inner = &after[..close];
        let tail = &after[close + 1..];
        let port = if tail.is_empty() {
            443
        } else {
            tail.strip_prefix(':')
                .ok_or_else(|| anyhow::anyhow!("invalid port syntax"))?
                .parse::<u16>()?
        };
        (inner.to_owned(), port)
    } else if let Some((h, p)) = authority.split_once(':') {
        (h.to_owned(), p.parse::<u16>()?)
    } else {
        (authority.to_owned(), 443)
    };
    ensure!(!host.is_empty() && port != 0, "invalid host or port");
    Ok((host, port, path_raw.to_owned()))
}

#[cfg(windows)]
fn winhttp_post_stream(
    req: &HttpStreamRequest,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<HttpStreamOutcome> {
    use anyhow::Context;
    use std::sync::atomic::Ordering;
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
        WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders,
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    };
    use windows_core::PCWSTR;

    struct HandleGuard(*mut core::ffi::c_void);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let (host, port, path) = parse_https_url(&req.url)?;
    let agent_w = to_wide("Lumen-Agent/0.10");
    let session = unsafe {
        WinHttpOpen(
            PCWSTR::from_raw(agent_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    ensure!(!session.is_null(), "WinHttpOpen failed");
    let _session_g = HandleGuard(session);
    let timeout_ms = (req.timeout_secs.clamp(10, 300) * 1000) as i32;
    unsafe { WinHttpSetTimeouts(session, 5_000, 10_000, 15_000, timeout_ms) }
        .context("WinHttpSetTimeouts failed")?;

    let host_w = to_wide(&host);
    let conn = unsafe { WinHttpConnect(session, PCWSTR::from_raw(host_w.as_ptr()), port, 0) };
    ensure!(!conn.is_null(), "WinHttpConnect failed");
    let _conn_g = HandleGuard(conn);

    let verb_w = to_wide("POST");
    let path_w = to_wide(&path);
    let hreq = unsafe {
        WinHttpOpenRequest(
            conn,
            PCWSTR::from_raw(verb_w.as_ptr()),
            PCWSTR::from_raw(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    ensure!(!hreq.is_null(), "WinHttpOpenRequest failed");
    let _req_g = HandleGuard(hreq);

    let disable_redirects = WINHTTP_DISABLE_REDIRECTS.to_le_bytes();
    unsafe {
        WinHttpSetOption(
            Some(hreq),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&disable_redirects),
        )
    }
    .context("WinHttpSetOption(WINHTTP_DISABLE_REDIRECTS) failed")?;

    let mut header_block = String::new();
    for (k, v) in &req.headers {
        header_block.push_str(k);
        header_block.push_str(": ");
        header_block.push_str(v);
        header_block.push_str("\r\n");
    }
    if !header_block.is_empty() {
        let headers_u16: Vec<u16> = header_block.encode_utf16().collect();
        unsafe {
            WinHttpAddRequestHeaders(
                hreq,
                &headers_u16,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        }
        .context("WinHttpAddRequestHeaders failed")?;
    }

    let body_len = u32::try_from(req.body.len())?;
    let body_ptr = (!req.body.is_empty()).then_some(req.body.as_ptr().cast());
    unsafe { WinHttpSendRequest(hreq, None, body_ptr, body_len, body_len, 0) }
        .context("WinHttpSendRequest failed")?;
    unsafe { WinHttpReceiveResponse(hreq, std::ptr::null_mut()) }
        .context("WinHttpReceiveResponse failed")?;

    let mut status: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    let mut idx: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            hreq,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut status_len,
            &mut idx,
        )
    }
    .context("WinHttpQueryHeaders(STATUS_CODE) failed")?;
    ensure!(
        !(300..400).contains(&status),
        "provider returned HTTP redirect ({status}); configure final URL directly"
    );

    let mut buf = [0u8; 8192];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(HttpStreamOutcome {
                status: 0,
                content_type: None,
            });
        }
        let mut avail: u32 = 0;
        unsafe { WinHttpQueryDataAvailable(hreq, &mut avail) }
            .context("WinHttpQueryDataAvailable failed")?;
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(buf.len()) as u32;
        let mut read: u32 = 0;
        unsafe { WinHttpReadData(hreq, buf.as_mut_ptr().cast(), to_read, &mut read) }
            .context("WinHttpReadData failed")?;
        if read == 0 {
            break;
        }
        if !on_chunk(&buf[..read as usize])? {
            break;
        }
    }

    Ok(HttpStreamOutcome {
        status: status as u16,
        content_type: None,
    })
}

#[cfg(windows)]
mod windows_impl {
    use super::*;
    use anyhow::Context;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetClientRect,
        GetWindowLongPtrW, IDC_ARROW, LoadCursorW, MINMAXINFO, RegisterClassW, SW_RESTORE, SW_SHOW,
        SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CLOSE,
        WM_GETMINMAXINFO, WM_SIZE, WNDCLASSW, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{HSTRING, PCWSTR};

    static CLASS_REGISTERED: OnceLock<()> = OnceLock::new();

    fn scale_dip(dip: i32, dpi: u32) -> i32 {
        let effective = i64::from(dpi.max(96));
        ((i64::from(dip) * effective + 48) / 96) as i32
    }

    fn ensure_class_registered() -> Result<()> {
        if CLASS_REGISTERED.get().is_some() {
            return Ok(());
        }
        unsafe {
            let hinst = GetModuleHandleW(None)?;
            let class_h = HSTRING::from(LUMEN_AGENT_CLASS);
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(agent_wnd_proc),
                hInstance: hinst.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: PCWSTR(class_h.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
        }
        let _ = CLASS_REGISTERED.set(());
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_agent_window(
        inner: &Rc<AgentWindowInner>,
        owner: Option<HWND>,
        user_data_dir: &Path,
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

        let existing_raw = inner.hwnd.get();
        if existing_raw != 0 {
            let hwnd = HWND(existing_raw as *mut core::ffi::c_void);
            let _ = crate::settings_window::apply_window_theme_and_corners(hwnd, dark_mode);
            unsafe {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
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
                WS_OVERLAPPEDWINDOW,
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

        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let w = scale_dip(AGENT_LOGICAL_WIDTH, dpi);
        let h = scale_dip(AGENT_LOGICAL_HEIGHT, dpi);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let anchor = owner.unwrap_or(hwnd);
        let mon = unsafe { MonitorFromWindow(anchor, MONITOR_DEFAULTTONEAREST) };
        let (x, y) = if unsafe { GetMonitorInfoW(mon, &mut mi).as_bool() } {
            let wr = mi.rcWork;
            (
                wr.left + ((wr.right - wr.left - w) / 2).max(0),
                wr.top + ((wr.bottom - wr.top - h) / 2).max(0),
            )
        } else {
            (120, 80)
        };
        unsafe {
            let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER);
        }
        let _ = crate::settings_window::apply_window_theme_and_corners(hwnd, dark_mode);

        let host = crate::webview::WebViewHost::create(crate::webview::WebViewConfig {
            parent_hwnd: hwnd,
            user_data_dir: user_data_dir.to_path_buf(),
            initial_url: agent_url(),
            enable_web_messages: true,
            transparent_background: false,
            registry,
            inbound_tx,
            notify_msg,
        })
        .context("create WebView2 for AgentWindow")?;
        *inner.webview.borrow_mut() = Some(host);

        let mut rc = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rc).is_ok() }
            && let Some(wv) = inner.webview.borrow().as_ref()
        {
            let _ = wv.resize((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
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
        match msg {
            WM_SIZE if !ptr.is_null() => {
                let inner = unsafe { &*ptr };
                let width = (lparam.0 & 0xFFFF) as i32;
                let height = ((lparam.0 >> 16) & 0xFFFF) as i32;
                if let Ok(guard) = inner.webview.try_borrow()
                    && let Some(wv) = guard.as_ref()
                {
                    let _ = wv.resize(width.max(1), height.max(1));
                }
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mmi = lparam.0 as *mut MINMAXINFO;
                if !mmi.is_null() {
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                    unsafe {
                        (*mmi).ptMinTrackSize.x = scale_dip(AGENT_MIN_WIDTH, dpi);
                        (*mmi).ptMinTrackSize.y = scale_dip(AGENT_MIN_HEIGHT, dpi);
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                unsafe {
                    let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
                }
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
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
}
