//! Unified safe WinHTTP client wrapper with immediate cancellation handle abort.
//!
//! Centralizes all Windows WinHTTP session/connection/request handle lifecycle,
//! system proxy (`WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY`), redirect hardening,
//! and responsive abort-on-cancel so stopping an AI stream or closing a window
//! never blocks waiting on a 30-90s socket receive timeout.

#[cfg(windows)]
use anyhow::Context;
use anyhow::{Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// WinHTTP timeout configuration (in milliseconds) for resolve, connect, send, and receive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinHttpTimeouts {
    pub resolve_ms: i32,
    pub connect_ms: i32,
    pub send_ms: i32,
    pub receive_ms: i32,
}

impl WinHttpTimeouts {
    /// Default WinHTTP timeouts suitable for standard requests and large binary streaming.
    pub const DEFAULT: Self = Self {
        resolve_ms: 5_000,
        connect_ms: 10_000,
        send_ms: 15_000,
        receive_ms: 60_000,
    };

    /// Short probe timeouts (~5-6s) for direct GitHub checks before mirror/CDN fallback.
    pub const FAST_PROBE: Self = Self {
        resolve_ms: 4_000,
        connect_ms: 5_000,
        send_ms: 5_000,
        receive_ms: 6_000,
    };

    /// Validates that all timeout components are strictly positive milliseconds.
    pub fn validate(self) -> Result<()> {
        ensure!(
            self.resolve_ms > 0 && self.connect_ms > 0 && self.send_ms > 0 && self.receive_ms > 0,
            "WinHTTP timeouts must be positive milliseconds"
        );
        Ok(())
    }
}

/// Redirect handling policy enforced on every WinHTTP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectPolicy {
    /// Disable HTTP redirects entirely (used for AI providers and currency endpoints).
    Disallow,
    /// Allow HTTPS->HTTPS redirects only, never downgrading HTTPS to HTTP, and re-validate
    /// the post-redirect URL against `validate_download_url`.
    HttpsOnlyNoDowngrade,
}

/// Request specification for [`send_request_stream`].
#[derive(Clone, Debug)]
pub struct WinHttpRequest<'a> {
    pub method: &'a str,
    pub host: &'a str,
    pub port: u16,
    pub path: &'a str,
    pub is_https: bool,
    pub user_agent: &'a str,
    pub headers: &'a [(String, String)],
    pub body: Option<&'a [u8]>,
    pub timeouts: WinHttpTimeouts,
    /// Optional receive timeout applied after response headers arrive (for large downloads).
    pub streaming_receive_ms: Option<i32>,
    pub redirect_policy: RedirectPolicy,
    pub allow_loopback_http: bool,
}

/// Response status and headers available before reading the response body stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WinHttpResponseMeta {
    pub status: u16,
    pub content_length: Option<u64>,
    pub content_type: Option<String>,
    pub cancelled: bool,
}

/// Parses an `https://host[:port]/path` URL into `(host, port, path)` for WinHTTP.
pub fn parse_https_url(url: &str) -> Result<(String, u16, String)> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("HTTPS://"))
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

/// Thread-safe, exactly-once closeable handle wrapper supporting immediate out-of-band abort.
///
/// Calling [`AbortableHandle::close_once`] from a cancellation watcher atomically takes the
/// underlying handle address and invokes `close_fn` at most once, preventing double-close races
/// while waking any blocked synchronous WinHTTP call immediately.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct AbortableHandle {
    raw: Mutex<Option<usize>>,
    close_fn: fn(usize),
}

#[cfg_attr(not(windows), allow(dead_code))]
impl AbortableHandle {
    pub fn new(raw: usize, close_fn: fn(usize)) -> Arc<Self> {
        Arc::new(Self {
            raw: Mutex::new((raw != 0).then_some(raw)),
            close_fn,
        })
    }

    pub fn close_once(&self) -> bool {
        let taken = match self.raw.lock() {
            Ok(mut guard) => guard.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        };
        if let Some(handle) = taken {
            (self.close_fn)(handle);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub fn is_open(&self) -> bool {
        match self.raw.lock() {
            Ok(guard) => guard.is_some(),
            Err(poisoned) => poisoned.into_inner().is_some(),
        }
    }
}

impl Drop for AbortableHandle {
    fn drop(&mut self) {
        let _ = self.close_once();
    }
}

/// Scoped cancellation watcher that aborts an [`AbortableHandle`] promptly when `cancel` fires,
/// and joins cleanly without leaking threads when the request finishes.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) struct CancelWatcherGuard {
    done: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl CancelWatcherGuard {
    /// Spawns a watcher polling `cancel` every `poll_interval` while waiting on a `Condvar`
    /// that wakes immediately on drop.
    pub fn spawn(
        handle: Arc<AbortableHandle>,
        cancel: &AtomicBool,
        poll_interval: Duration,
    ) -> Self {
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        if cancel.load(Ordering::Acquire) {
            let _ = handle.close_once();
            return Self { done, thread: None };
        }
        // SAFETY: The watcher thread is strictly joined inside `Drop::drop` before `cancel`
        // (which outlives `Self` by caller stack discipline) can ever become invalid.
        let cancel_addr = std::ptr::from_ref(cancel) as usize;
        let done_clone = Arc::clone(&done);
        let thread = std::thread::Builder::new()
            .name("lumen-winhttp-cancel".into())
            .spawn(move || {
                let (lock, cv) = &*done_clone;
                let mut finished = match lock.lock() {
                    Ok(g) => g,
                    Err(p) => p.into_inner(),
                };
                while !*finished {
                    // SAFETY: `Self::drop` sets `*finished = true`, notifies `cv`, and joins
                    // this thread before returning to the caller that owns `cancel`.
                    let cancelled =
                        unsafe { &*(cancel_addr as *const AtomicBool) }.load(Ordering::Acquire);
                    if cancelled {
                        let _ = handle.close_once();
                        break;
                    }
                    let (guard, _) = match cv.wait_timeout(finished, poll_interval) {
                        Ok(res) => res,
                        Err(p) => p.into_inner(),
                    };
                    finished = guard;
                }
            })
            .ok();
        Self { done, thread }
    }
}

impl Drop for CancelWatcherGuard {
    fn drop(&mut self) {
        let (lock, cv) = &*self.done;
        {
            let mut finished = match lock.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            *finished = true;
            cv.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Performs a WinHTTP request and streams response chunks to `on_chunk`.
///
/// - Invokes `on_meta` once response headers are received (before body streaming).
/// - Monitors `cancel` out-of-band on Windows and immediately closes the request handle via
///   `WinHttpCloseHandle` so blocked socket waits abort within ~25 ms instead of hanging 90s.
/// - Returns `Ok(WinHttpResponseMeta { cancelled: true, .. })` when cancelled mid-flight.
#[cfg(windows)]
pub fn send_request_stream<FMeta, FChunk>(
    req: &WinHttpRequest<'_>,
    cancel: &AtomicBool,
    on_meta: FMeta,
    mut on_chunk: FChunk,
) -> Result<WinHttpResponseMeta>
where
    FMeta: FnOnce(&WinHttpResponseMeta) -> Result<()>,
    FChunk: FnMut(&[u8]) -> Result<bool>,
{
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
        WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
        WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_OPTION_URL, WINHTTP_QUERY_CONTENT_LENGTH,
        WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_NUMBER64,
        WINHTTP_QUERY_STATUS_CODE, WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect,
        WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders,
        WinHttpQueryOption, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetOption, WinHttpSetTimeouts,
    };
    use windows_core::PCWSTR;

    fn close_winhttp_raw(raw: usize) {
        if raw != 0 {
            unsafe {
                let _ = WinHttpCloseHandle(raw as *mut core::ffi::c_void);
            }
        }
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    req.timeouts.validate()?;
    if cancel.load(Ordering::Acquire) {
        return Ok(WinHttpResponseMeta {
            status: 0,
            content_length: None,
            content_type: None,
            cancelled: true,
        });
    }

    let agent_w = to_wide_null(req.user_agent);
    let session_raw = unsafe {
        WinHttpOpen(
            PCWSTR::from_raw(agent_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    ensure!(!session_raw.is_null(), "WinHttpOpen failed");
    let _session = AbortableHandle::new(session_raw as usize, close_winhttp_raw);

    unsafe {
        WinHttpSetTimeouts(
            session_raw,
            req.timeouts.resolve_ms,
            req.timeouts.connect_ms,
            req.timeouts.send_ms,
            req.timeouts.receive_ms,
        )
    }
    .context("WinHttpSetTimeouts failed")?;

    let host_clean = req.host.trim_start_matches('[').trim_end_matches(']');
    let host_w = to_wide_null(host_clean);
    let conn_raw =
        unsafe { WinHttpConnect(session_raw, PCWSTR::from_raw(host_w.as_ptr()), req.port, 0) };
    ensure!(!conn_raw.is_null(), "WinHttpConnect failed");
    let _conn = AbortableHandle::new(conn_raw as usize, close_winhttp_raw);

    let verb_w = to_wide_null(req.method);
    let path_w = to_wide_null(req.path);
    let flags = if req.is_https {
        WINHTTP_FLAG_SECURE
    } else {
        WINHTTP_OPEN_REQUEST_FLAGS(0)
    };
    let hreq_raw = unsafe {
        WinHttpOpenRequest(
            conn_raw,
            PCWSTR::from_raw(verb_w.as_ptr()),
            PCWSTR::from_raw(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        )
    };
    ensure!(!hreq_raw.is_null(), "WinHttpOpenRequest failed");
    let req_handle = AbortableHandle::new(hreq_raw as usize, close_winhttp_raw);

    match req.redirect_policy {
        RedirectPolicy::Disallow => {
            let disable_redirects = WINHTTP_DISABLE_REDIRECTS.to_le_bytes();
            unsafe {
                WinHttpSetOption(
                    Some(hreq_raw),
                    WINHTTP_OPTION_DISABLE_FEATURE,
                    Some(&disable_redirects),
                )
            }
            .context("WinHttpSetOption(WINHTTP_DISABLE_REDIRECTS) failed")?;
        }
        RedirectPolicy::HttpsOnlyNoDowngrade => {
            let policy = if req.is_https {
                WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_le_bytes()
            } else {
                WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_le_bytes()
            };
            unsafe {
                WinHttpSetOption(
                    Some(hreq_raw),
                    WINHTTP_OPTION_REDIRECT_POLICY,
                    Some(&policy),
                )
            }
            .context("WinHttpSetOption(WINHTTP_OPTION_REDIRECT_POLICY) failed")?;
        }
    }

    if !req.headers.is_empty() {
        let mut header_block = String::new();
        for (k, v) in req.headers {
            header_block.push_str(k);
            header_block.push_str(": ");
            header_block.push_str(v);
            header_block.push_str("\r\n");
        }
        let headers_u16: Vec<u16> = header_block.encode_utf16().collect();
        unsafe {
            WinHttpAddRequestHeaders(
                hreq_raw,
                &headers_u16,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
        }
        .context("WinHttpAddRequestHeaders failed")?;
    }

    // Arm the cancel watcher before entering blocking WinHTTP I/O so Stop/Close aborts immediately.
    let _cancel_watcher =
        CancelWatcherGuard::spawn(Arc::clone(&req_handle), cancel, Duration::from_millis(25));

    let (body_ptr, body_len) = match req.body {
        Some(bytes) if !bytes.is_empty() => {
            (Some(bytes.as_ptr().cast()), u32::try_from(bytes.len())?)
        }
        _ => (None, 0),
    };

    if let Err(err) = unsafe { WinHttpSendRequest(hreq_raw, None, body_ptr, body_len, body_len, 0) }
    {
        if cancel.load(Ordering::Acquire) {
            return Ok(WinHttpResponseMeta {
                status: 0,
                content_length: None,
                content_type: None,
                cancelled: true,
            });
        }
        return Err(err).context("WinHttpSendRequest failed");
    }

    if let Err(err) = unsafe { WinHttpReceiveResponse(hreq_raw, std::ptr::null_mut()) } {
        if cancel.load(Ordering::Acquire) {
            return Ok(WinHttpResponseMeta {
                status: 0,
                content_length: None,
                content_type: None,
                cancelled: true,
            });
        }
        return Err(err).context("WinHttpReceiveResponse failed");
    }

    if matches!(req.redirect_policy, RedirectPolicy::HttpsOnlyNoDowngrade) {
        let mut url_bytes: u32 = 0;
        let _ = unsafe { WinHttpQueryOption(hreq_raw, WINHTTP_OPTION_URL, None, &mut url_bytes) };
        if url_bytes > 0 {
            let words = (url_bytes as usize).div_ceil(2);
            let mut wide = vec![0u16; words];
            let mut actual_bytes = (words * 2) as u32;
            if unsafe {
                WinHttpQueryOption(
                    hreq_raw,
                    WINHTTP_OPTION_URL,
                    Some(wide.as_mut_ptr().cast()),
                    &mut actual_bytes,
                )
            }
            .is_ok()
            {
                let used = ((actual_bytes as usize) / 2).min(wide.len());
                let end = wide[..used].iter().position(|&c| c == 0).unwrap_or(used);
                let final_url = String::from_utf16_lossy(&wide[..end]);
                let final_parsed = crate::gemma_runtime::validate_download_url(
                    &final_url,
                    req.allow_loopback_http,
                )
                .with_context(|| format!("redirected to disallowed URL '{final_url}'"))?;
                if req.is_https {
                    ensure!(
                        final_parsed.is_https,
                        "refusing HTTPS-to-HTTP downgrade redirect to '{final_url}'"
                    );
                }
            }
        }
    }

    let mut status: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    let mut idx: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            hreq_raw,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut status_len,
            &mut idx,
        )
    }
    .context("WinHttpQueryHeaders(STATUS_CODE) failed")?;

    let mut content_len: u64 = 0;
    let mut content_len_size = std::mem::size_of::<u64>() as u32;
    let mut cl_index: u32 = 0;
    let content_length = if unsafe {
        WinHttpQueryHeaders(
            hreq_raw,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
            PCWSTR::null(),
            Some((&raw mut content_len).cast()),
            &mut content_len_size,
            &mut cl_index,
        )
    }
    .is_ok()
    {
        Some(content_len)
    } else {
        None
    };

    let mut ct_bytes: u32 = 0;
    let mut ct_index: u32 = 0;
    let _ = unsafe {
        WinHttpQueryHeaders(
            hreq_raw,
            WINHTTP_QUERY_CONTENT_TYPE,
            PCWSTR::null(),
            None,
            &mut ct_bytes,
            &mut ct_index,
        )
    };
    let content_type = if ct_bytes > 0 && ct_bytes <= 1024 {
        let words = (ct_bytes as usize).div_ceil(2);
        let mut wide = vec![0u16; words];
        let mut actual = (words * 2) as u32;
        let mut ct_idx2: u32 = 0;
        if unsafe {
            WinHttpQueryHeaders(
                hreq_raw,
                WINHTTP_QUERY_CONTENT_TYPE,
                PCWSTR::null(),
                Some(wide.as_mut_ptr().cast()),
                &mut actual,
                &mut ct_idx2,
            )
        }
        .is_ok()
        {
            let used = ((actual as usize) / 2).min(wide.len());
            let end = wide[..used].iter().position(|&c| c == 0).unwrap_or(used);
            let s = String::from_utf16_lossy(&wide[..end]).trim().to_string();
            (!s.is_empty()).then_some(s)
        } else {
            None
        }
    } else {
        None
    };

    let meta = WinHttpResponseMeta {
        status: status as u16,
        content_length,
        content_type,
        cancelled: false,
    };

    on_meta(&meta)?;

    if let Some(stream_recv_ms) = req.streaming_receive_ms
        && stream_recv_ms > req.timeouts.receive_ms
    {
        unsafe {
            WinHttpSetTimeouts(
                hreq_raw,
                WinHttpTimeouts::DEFAULT.resolve_ms,
                WinHttpTimeouts::DEFAULT.connect_ms,
                WinHttpTimeouts::DEFAULT.send_ms,
                stream_recv_ms,
            )
        }
        .context("WinHttpSetTimeouts(streaming) failed")?;
    }

    let mut buf = [0u8; 8192];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(WinHttpResponseMeta {
                cancelled: true,
                ..meta
            });
        }
        let mut avail: u32 = 0;
        if let Err(err) = unsafe { WinHttpQueryDataAvailable(hreq_raw, &mut avail) } {
            if cancel.load(Ordering::Acquire) {
                return Ok(WinHttpResponseMeta {
                    cancelled: true,
                    ..meta
                });
            }
            return Err(err).context("WinHttpQueryDataAvailable failed");
        }
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(buf.len()) as u32;
        let mut read: u32 = 0;
        if let Err(err) =
            unsafe { WinHttpReadData(hreq_raw, buf.as_mut_ptr().cast(), to_read, &mut read) }
        {
            if cancel.load(Ordering::Acquire) {
                return Ok(WinHttpResponseMeta {
                    cancelled: true,
                    ..meta
                });
            }
            return Err(err).context("WinHttpReadData failed");
        }
        if read == 0 {
            break;
        }
        if !on_chunk(&buf[..read as usize])? {
            break;
        }
    }

    Ok(meta)
}

#[cfg(not(windows))]
pub fn send_request_stream<FMeta, FChunk>(
    req: &WinHttpRequest<'_>,
    cancel: &AtomicBool,
    _on_meta: FMeta,
    _on_chunk: FChunk,
) -> Result<WinHttpResponseMeta>
where
    FMeta: FnOnce(&WinHttpResponseMeta) -> Result<()>,
    FChunk: FnMut(&[u8]) -> Result<bool>,
{
    req.timeouts.validate()?;
    ensure!(!cancel.load(Ordering::Acquire), "request cancelled");
    anyhow::bail!("WinHTTP transport is only supported on Windows")
}

/// Convenience helper for bounded HTTPS GET requests returning the full response body.
pub fn get_https_bytes(
    url: &str,
    max_bytes: usize,
    user_agent: &str,
    timeouts: WinHttpTimeouts,
    cancel: &AtomicBool,
) -> Result<Vec<u8>> {
    let (host, port, path) = parse_https_url(url)?;
    let req = WinHttpRequest {
        method: "GET",
        host: &host,
        port,
        path: &path,
        is_https: true,
        user_agent,
        headers: &[],
        body: None,
        timeouts,
        streaming_receive_ms: None,
        redirect_policy: RedirectPolicy::Disallow,
        allow_loopback_http: false,
    };
    let mut out = Vec::new();
    let meta = send_request_stream(
        &req,
        cancel,
        |meta| {
            ensure!(
                (200..300).contains(&meta.status),
                "server returned HTTP {}",
                meta.status
            );
            if let Some(cl) = meta.content_length {
                ensure!(
                    cl <= max_bytes as u64,
                    "response Content-Length ({cl}) exceeds {max_bytes} bytes limit"
                );
            }
            Ok(())
        },
        |chunk| {
            ensure!(
                out.len() + chunk.len() <= max_bytes,
                "response exceeded {max_bytes} bytes limit"
            );
            out.extend_from_slice(chunk);
            Ok(true)
        },
    )?;
    ensure!(!meta.cancelled, "request cancelled");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn mock_close_counter(raw: usize) {
        let counter = unsafe { &*(raw as *const AtomicUsize) };
        counter.fetch_add(1, Ordering::SeqCst);
    }

    #[test]
    fn parse_https_url_handles_default_custom_ports_and_ipv6() {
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
        assert_eq!(
            parse_https_url("https://[::1]:8443/health").unwrap(),
            ("::1".to_string(), 8443, "/health".to_string())
        );
        assert!(parse_https_url("http://127.0.0.1:8000/v1").is_err());
        assert!(parse_https_url("https://user@example.com/v1").is_err());
    }

    #[test]
    fn abortable_handle_and_cancel_watcher_close_promptly_and_exactly_once() {
        let close_count = AtomicUsize::new(0);
        let handle = AbortableHandle::new(
            std::ptr::from_ref(&close_count) as usize,
            mock_close_counter,
        );
        let cancel = AtomicBool::new(false);

        {
            let _watcher =
                CancelWatcherGuard::spawn(Arc::clone(&handle), &cancel, Duration::from_millis(5));
            assert!(handle.is_open());
            cancel.store(true, Ordering::Release);
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while handle.is_open() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                !handle.is_open(),
                "cancel watcher must close handle immediately when cancel flag flips"
            );
        }

        // Subsequent explicit close and drop must not double-close.
        assert!(!handle.close_once());
        drop(handle);
        assert_eq!(close_count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn cancel_watcher_exits_cleanly_on_normal_completion() {
        let close_count = AtomicUsize::new(0);
        let handle = AbortableHandle::new(
            std::ptr::from_ref(&close_count) as usize,
            mock_close_counter,
        );
        let cancel = AtomicBool::new(false);
        {
            let _watcher =
                CancelWatcherGuard::spawn(Arc::clone(&handle), &cancel, Duration::from_millis(200));
            assert!(handle.is_open());
        }
        // Still open after watcher exits cleanly; dropping handle closes it once.
        assert!(handle.is_open());
        drop(handle);
        assert_eq!(close_count.load(Ordering::SeqCst), 1);
    }
}
