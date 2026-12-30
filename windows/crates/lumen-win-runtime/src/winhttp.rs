//! Unified safe WinHTTP client wrapper with resilient proxy fallback and immediate cancellation.
//!
//! Centralizes all Windows WinHTTP session/connection/request handle lifecycle,
//! sanitized IE/environment/automatic proxy resolution with direct-connect fallback,
//! redirect hardening, and responsive abort-on-cancel so stopping an AI stream or
//! closing a window never blocks waiting on a 30-90s socket receive timeout.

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

/// WinHTTP proxy access strategy attempted for an outbound request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyStrategy {
    /// System automatic proxy detection (PAC / WPAD / OS defaults).
    AutomaticProxy,
    /// Explicit HTTP/HTTPS proxy server list with optional bypass list.
    NamedProxy {
        proxy: String,
        bypass: Option<String>,
    },
    /// Direct TCP/TLS connection bypassing any configured proxy.
    DirectNoProxy,
}

impl ProxyStrategy {
    pub fn label(&self) -> String {
        match self {
            Self::AutomaticProxy => "auto-proxy".to_string(),
            Self::NamedProxy { proxy, .. } => format!("proxy({proxy})"),
            Self::DirectNoProxy => "direct".to_string(),
        }
    }
}

/// Cross-platform representation of Windows `WINHTTP_CURRENT_USER_IE_PROXY_CONFIG`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IeProxySnapshot {
    pub auto_detect: bool,
    pub auto_config_url: Option<String>,
    pub proxy: Option<String>,
    pub proxy_bypass: Option<String>,
}

/// Converts a WinHTTP Win32 error code (12000..=12192) into its `HRESULT` representation.
pub const fn winhttp_error_hresult(code: u32) -> u32 {
    0x8007_0000 | code
}

/// Returns `true` when a WinHTTP HRESULT indicates a proxy or transport connectivity failure
/// that is safe to retry with a fallback [`ProxyStrategy`] before response headers arrive.
/// TLS certificate/security failures (`0x80072F8F`) are intentionally never retried.
pub const fn is_retryable_proxy_connect_hresult(hr: u32) -> bool {
    matches!(
        hr,
        0x8007_2EE2 // ERROR_WINHTTP_TIMEOUT (12002)
            | 0x8007_2EE5 // ERROR_WINHTTP_INVALID_URL (12005)
            | 0x8007_2EE6 // ERROR_WINHTTP_UNRECOGNIZED_SCHEME (12006)
            | 0x8007_2EE7 // ERROR_WINHTTP_NAME_NOT_RESOLVED (12007)
            | 0x8007_2EFD // ERROR_WINHTTP_CANNOT_CONNECT (12029)
            | 0x8007_2EFE // ERROR_WINHTTP_CONNECTION_ERROR (12030)
            | 0x8007_2F78 // ERROR_WINHTTP_INVALID_SERVER_RESPONSE (12152)
            | 0x8007_2F86 // ERROR_WINHTTP_BAD_AUTO_PROXY_SCRIPT (12166)
            | 0x8007_2F87 // ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT (12167)
            | 0x8007_2F92 // ERROR_WINHTTP_AUTO_PROXY_SERVICE_ERROR (12178)
            | 0x8007_2F94 // ERROR_WINHTTP_AUTODETECTION_FAILED (12180)
    )
}

/// Returns `true` when `host` resolves to the local loopback interface (`localhost`, `127.0.0.0/8`, `::1`).
pub fn is_loopback_host(host: &str) -> bool {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if clean == "localhost" {
        return true;
    }
    if let Ok(ip) = clean.parse::<std::net::IpAddr>() {
        return ip.is_loopback();
    }
    false
}

/// Returns `true` when `host` targets loopback, an RFC 1918 / RFC 6598 Tailscale CGNAT /
/// IPv6 ULA private LAN address, a valid `.local` mDNS hostname, or a Tailscale `*.ts.net`
/// MagicDNS hostname — targets that must always bypass system HTTP proxies.
pub fn is_local_or_private_lan_host(host: &str) -> bool {
    is_loopback_host(host)
        || lumen_net::is_allowed_local_http_host(
            host.trim(),
            lumen_net::LocalHttpPolicy::LoopbackAndPrivateLan,
        )
}

fn clean_http_proxy_endpoint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("socks://")
        || lower.starts_with("socks4://")
        || lower.starts_with("socks4a://")
        || lower.starts_with("socks5://")
        || lower.starts_with("socks5h://")
    {
        return None;
    }
    let stripped = if lower.starts_with("http://") {
        &trimmed[7..]
    } else if lower.starts_with("https://") {
        &trimmed[8..]
    } else if trimmed.contains("://") {
        return None;
    } else {
        trimmed
    };
    let clean = stripped.trim().trim_end_matches('/');
    if clean.is_empty()
        || clean.contains('@')
        || clean.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(clean.to_string())
}

/// Sanitizes a Windows IE / registry `ProxyServer` string for `WINHTTP_ACCESS_TYPE_NAMED_PROXY`.
///
/// Strips `socks=` / `ftp=` segments that WinHTTP cannot handle (commonly written by Clash,
/// Mihomo, or v2rayN) and normalizes `http://` / `https://` prefixes. Returns `None` if no
/// WinHTTP-compatible HTTP/HTTPS proxy endpoint remains.
pub fn sanitize_ie_proxy_server(raw: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for token in raw
        .split([';', ' ', '\t', '\r', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let entry = if let Some((scheme_raw, addr_raw)) = token.split_once('=') {
            let scheme = scheme_raw.trim().to_ascii_lowercase();
            if scheme != "http" && scheme != "https" {
                continue;
            }
            let clean_addr = clean_http_proxy_endpoint(addr_raw)?;
            format!("{scheme}={clean_addr}")
        } else {
            let Some(clean_addr) = clean_http_proxy_endpoint(token) else {
                continue;
            };
            clean_addr
        };
        if !parts.contains(&entry) {
            parts.push(entry);
        }
    }
    (!parts.is_empty()).then(|| parts.join(";"))
}

/// Returns `true` when `host` matches any rule in a `NO_PROXY` / `lpszProxyBypass` list.
pub fn host_matches_no_proxy(host: &str, no_proxy: &str) -> bool {
    let target = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if target.is_empty() {
        return false;
    }
    for raw_rule in no_proxy.split([',', ';', ' ', '\t']) {
        let rule = raw_rule.trim().to_ascii_lowercase();
        if rule.is_empty() {
            continue;
        }
        if rule == "*" {
            return true;
        }
        if rule == "<local>" {
            if !target.contains('.') {
                return true;
            }
            continue;
        }
        let rule_no_port = if let Some(after) = rule.strip_prefix('[') {
            after
                .split_once(']')
                .map_or(rule.as_str(), |(inner, _)| inner)
        } else if rule.matches(':').count() == 1 {
            rule.split_once(':').map_or(rule.as_str(), |(h, _)| h)
        } else {
            rule.as_str()
        };
        let rule_clean = rule_no_port.trim_start_matches('*');
        if rule_clean.is_empty() {
            continue;
        }
        let bare = rule_clean.trim_start_matches('.');
        if target == bare || target.ends_with(&format!(".{bare}")) {
            return true;
        }
    }
    false
}

/// Resolves an HTTP/HTTPS proxy from standard environment variables (`HTTPS_PROXY`, `HTTP_PROXY`,
/// `ALL_PROXY`, and `NO_PROXY`), returning `None` for loopback hosts, bypassed hosts, or SOCKS-only values.
pub fn parse_env_proxy(
    is_https: bool,
    host: &str,
    env_lookup: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    if is_local_or_private_lan_host(host) {
        return None;
    }
    for np_key in ["NO_PROXY", "no_proxy"] {
        if let Some(np) = env_lookup(np_key)
            && host_matches_no_proxy(host, &np)
        {
            return None;
        }
    }
    let keys: &[&str] = if is_https {
        &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
    } else {
        &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    };
    for key in keys {
        if let Some(val) = env_lookup(key)
            && let Some(clean) = sanitize_ie_proxy_server(&val)
        {
            return Some(clean);
        }
    }
    None
}

/// Builds the ordered, deduplicated list of WinHTTP proxy strategies to attempt for `host`.
///
/// - Loopback targets always go strictly direct (`DirectNoProxy`).
/// - Non-loopback targets try sanitized environment/IE proxies first (stripping WinHTTP-incompatible
///   `socks=` entries), then `AutomaticProxy` when PAC/WPAD or OS defaults apply, and always keep
///   `DirectNoProxy` as the final fallback so stale or dead proxy ports never brick connectivity.
pub fn build_proxy_attempts(
    host: &str,
    _is_https: bool,
    ie: Option<&IeProxySnapshot>,
    env_proxy: Option<&str>,
) -> Vec<ProxyStrategy> {
    if is_local_or_private_lan_host(host) {
        return vec![ProxyStrategy::DirectNoProxy];
    }
    let mut attempts = Vec::new();
    let mut push_unique = |strategy: ProxyStrategy| {
        if !attempts.contains(&strategy) {
            attempts.push(strategy);
        }
    };

    if let Some(raw_env) = env_proxy
        && let Some(clean_env) = sanitize_ie_proxy_server(raw_env)
    {
        push_unique(ProxyStrategy::NamedProxy {
            proxy: clean_env,
            bypass: None,
        });
    }

    match ie {
        Some(cfg) => {
            let bypass = cfg
                .proxy_bypass
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let ie_bypassed = bypass
                .as_deref()
                .is_some_and(|list| host_matches_no_proxy(host, list));
            let has_manual_ie = cfg
                .proxy
                .as_deref()
                .is_some_and(|raw| !raw.trim().is_empty());
            if !ie_bypassed
                && let Some(raw_proxy) = cfg.proxy.as_deref()
                && let Some(clean_proxy) = sanitize_ie_proxy_server(raw_proxy)
            {
                push_unique(ProxyStrategy::NamedProxy {
                    proxy: clean_proxy,
                    bypass,
                });
            }
            let has_auto = cfg.auto_detect
                || cfg
                    .auto_config_url
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
            if has_auto || !has_manual_ie {
                push_unique(ProxyStrategy::AutomaticProxy);
            }
        }
        None => {
            push_unique(ProxyStrategy::AutomaticProxy);
        }
    }

    push_unique(ProxyStrategy::DirectNoProxy);
    attempts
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
/// - Resolves sanitized IE/environment/automatic proxy strategies and automatically falls back
///   to `WINHTTP_ACCESS_TYPE_NO_PROXY` when a stale or misconfigured proxy fails before headers.
/// - Invokes `on_meta` once response headers are received (before body streaming).
/// - Monitors `cancel` out-of-band on Windows and immediately closes the request handle via
///   `WinHttpCloseHandle` so blocked socket waits abort within ~25 ms instead of hanging 90s.
/// - Returns `Ok(WinHttpResponseMeta { cancelled: true, .. })` when cancelled mid-flight.
#[cfg(windows)]
pub fn send_request_stream<FMeta, FChunk>(
    req: &WinHttpRequest<'_>,
    cancel: &AtomicBool,
    on_meta: FMeta,
    on_chunk: FChunk,
) -> Result<WinHttpResponseMeta>
where
    FMeta: FnOnce(&WinHttpResponseMeta) -> Result<()>,
    FChunk: FnMut(&[u8]) -> Result<bool>,
{
    let attempts = resolve_proxy_attempts(req);
    send_request_stream_with_proxy_attempts(req, cancel, &attempts, on_meta, on_chunk)
}

#[cfg(windows)]
fn read_ie_proxy_config() -> Option<IeProxySnapshot> {
    use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WinHttpGetIEProxyConfigForCurrentUser,
    };
    use windows_core::PWSTR;

    struct IeProxyConfigGuard(WINHTTP_CURRENT_USER_IE_PROXY_CONFIG);

    impl Drop for IeProxyConfigGuard {
        fn drop(&mut self) {
            unsafe {
                for ptr in [
                    self.0.lpszAutoConfigUrl,
                    self.0.lpszProxy,
                    self.0.lpszProxyBypass,
                ] {
                    if !ptr.is_null() {
                        let _ = GlobalFree(Some(HGLOBAL(ptr.0.cast())));
                    }
                }
            }
        }
    }

    fn pwstr_to_opt(ptr: PWSTR) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let text = unsafe { ptr.to_string().ok()? };
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    let mut raw = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut raw) }.is_err() {
        return None;
    }
    let guard = IeProxyConfigGuard(raw);
    Some(IeProxySnapshot {
        auto_detect: guard.0.fAutoDetect.as_bool(),
        auto_config_url: pwstr_to_opt(guard.0.lpszAutoConfigUrl),
        proxy: pwstr_to_opt(guard.0.lpszProxy),
        proxy_bypass: pwstr_to_opt(guard.0.lpszProxyBypass),
    })
}

#[cfg(windows)]
fn resolve_proxy_attempts(req: &WinHttpRequest<'_>) -> Vec<ProxyStrategy> {
    if is_local_or_private_lan_host(req.host) {
        return vec![ProxyStrategy::DirectNoProxy];
    }
    let ie = read_ie_proxy_config();
    let env_proxy = parse_env_proxy(req.is_https, req.host, |k| std::env::var(k).ok());
    build_proxy_attempts(req.host, req.is_https, ie.as_ref(), env_proxy.as_deref())
}

#[cfg(windows)]
enum ProxyAttemptError {
    Retryable { label: String, err: anyhow::Error },
    Fatal(anyhow::Error),
}

#[cfg(windows)]
pub(crate) fn send_request_stream_with_proxy_attempts<FMeta, FChunk>(
    req: &WinHttpRequest<'_>,
    cancel: &AtomicBool,
    attempts: &[ProxyStrategy],
    on_meta: FMeta,
    mut on_chunk: FChunk,
) -> Result<WinHttpResponseMeta>
where
    FMeta: FnOnce(&WinHttpResponseMeta) -> Result<()>,
    FChunk: FnMut(&[u8]) -> Result<bool>,
{
    req.timeouts.validate()?;
    if cancel.load(Ordering::Acquire) {
        return Ok(WinHttpResponseMeta {
            status: 0,
            content_length: None,
            content_type: None,
            cancelled: true,
        });
    }

    let fallback_slice = [ProxyStrategy::DirectNoProxy];
    let effective_attempts = if attempts.is_empty() {
        &fallback_slice[..]
    } else {
        attempts
    };

    let mut on_meta_opt = Some(on_meta);
    let mut attempt_errors: Vec<String> = Vec::new();

    for (idx, strategy) in effective_attempts.iter().enumerate() {
        let has_more = idx + 1 < effective_attempts.len();
        match send_request_stream_single_attempt(
            req,
            cancel,
            strategy,
            has_more,
            &mut on_meta_opt,
            &mut on_chunk,
        ) {
            Ok(meta) => return Ok(meta),
            Err(ProxyAttemptError::Fatal(err)) => {
                if attempt_errors.is_empty() || on_meta_opt.is_none() {
                    return Err(err);
                }
                attempt_errors.push(format!("{}: {err:#}", strategy.label()));
                return Err(anyhow::anyhow!(
                    "WinHttpSendRequest failed across {} proxy attempts ({})",
                    attempt_errors.len(),
                    attempt_errors.join("; ")
                ));
            }
            Err(ProxyAttemptError::Retryable { label, err }) => {
                if !has_more || cancel.load(Ordering::Acquire) {
                    if attempt_errors.is_empty() {
                        return Err(err);
                    }
                    attempt_errors.push(format!("{label}: {err:#}"));
                    return Err(anyhow::anyhow!(
                        "WinHttpSendRequest failed across {} proxy attempts ({})",
                        attempt_errors.len(),
                        attempt_errors.join("; ")
                    ));
                }
                attempt_errors.push(format!("{label}: {err:#}"));
            }
        }
    }

    Err(anyhow::anyhow!(
        "WinHttpSendRequest failed: no proxy attempts executed"
    ))
}

#[cfg(windows)]
fn send_request_stream_single_attempt<FMeta, FChunk>(
    req: &WinHttpRequest<'_>,
    cancel: &AtomicBool,
    strategy: &ProxyStrategy,
    allow_retry: bool,
    on_meta: &mut Option<FMeta>,
    on_chunk: &mut FChunk,
) -> std::result::Result<WinHttpResponseMeta, ProxyAttemptError>
where
    FMeta: FnOnce(&WinHttpResponseMeta) -> Result<()>,
    FChunk: FnMut(&[u8]) -> Result<bool>,
{
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_NAMED_PROXY,
        WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_ADDREQ_FLAG_REPLACE,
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

    let agent_w = to_wide_null(req.user_agent);
    let session_raw = match strategy {
        ProxyStrategy::AutomaticProxy => unsafe {
            WinHttpOpen(
                PCWSTR::from_raw(agent_w.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        },
        ProxyStrategy::DirectNoProxy => unsafe {
            WinHttpOpen(
                PCWSTR::from_raw(agent_w.as_ptr()),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        },
        ProxyStrategy::NamedProxy { proxy, bypass } => {
            let proxy_w = to_wide_null(proxy);
            let bypass_w = bypass.as_deref().map(to_wide_null);
            let bypass_ptr = bypass_w
                .as_ref()
                .map_or(PCWSTR::null(), |w| PCWSTR::from_raw(w.as_ptr()));
            unsafe {
                WinHttpOpen(
                    PCWSTR::from_raw(agent_w.as_ptr()),
                    WINHTTP_ACCESS_TYPE_NAMED_PROXY,
                    PCWSTR::from_raw(proxy_w.as_ptr()),
                    bypass_ptr,
                    0,
                )
            }
        }
    };
    if session_raw.is_null() {
        let open_err =
            anyhow::Error::from(windows_core::Error::from_thread()).context("WinHttpOpen failed");
        return if allow_retry && !matches!(strategy, ProxyStrategy::DirectNoProxy) {
            Err(ProxyAttemptError::Retryable {
                label: strategy.label(),
                err: open_err,
            })
        } else {
            Err(ProxyAttemptError::Fatal(open_err))
        };
    }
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
    .context("WinHttpSetTimeouts failed")
    .map_err(ProxyAttemptError::Fatal)?;

    let host_clean = req.host.trim_start_matches('[').trim_end_matches(']');
    let host_w = to_wide_null(host_clean);
    let conn_raw =
        unsafe { WinHttpConnect(session_raw, PCWSTR::from_raw(host_w.as_ptr()), req.port, 0) };
    if conn_raw.is_null() {
        return Err(ProxyAttemptError::Fatal(anyhow::anyhow!(
            "WinHttpConnect failed"
        )));
    }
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
    if hreq_raw.is_null() {
        return Err(ProxyAttemptError::Fatal(anyhow::anyhow!(
            "WinHttpOpenRequest failed"
        )));
    }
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
            .context("WinHttpSetOption(WINHTTP_DISABLE_REDIRECTS) failed")
            .map_err(ProxyAttemptError::Fatal)?;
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
            .context("WinHttpSetOption(WINHTTP_OPTION_REDIRECT_POLICY) failed")
            .map_err(ProxyAttemptError::Fatal)?;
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
        .context("WinHttpAddRequestHeaders failed")
        .map_err(ProxyAttemptError::Fatal)?;
    }

    // Arm the cancel watcher before entering blocking WinHTTP I/O so Stop/Close aborts immediately.
    let _cancel_watcher =
        CancelWatcherGuard::spawn(Arc::clone(&req_handle), cancel, Duration::from_millis(25));

    let (body_ptr, body_len) = match req.body {
        Some(bytes) if !bytes.is_empty() => (
            Some(bytes.as_ptr().cast()),
            u32::try_from(bytes.len()).map_err(|e| ProxyAttemptError::Fatal(e.into()))?,
        ),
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
        let hr = err.code().0 as u32;
        let wrapped = anyhow::Error::from(err).context("WinHttpSendRequest failed");
        return if allow_retry && is_retryable_proxy_connect_hresult(hr) {
            Err(ProxyAttemptError::Retryable {
                label: strategy.label(),
                err: wrapped,
            })
        } else {
            Err(ProxyAttemptError::Fatal(wrapped))
        };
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
        let hr = err.code().0 as u32;
        let wrapped = anyhow::Error::from(err).context("WinHttpReceiveResponse failed");
        return if allow_retry && is_retryable_proxy_connect_hresult(hr) {
            Err(ProxyAttemptError::Retryable {
                label: strategy.label(),
                err: wrapped,
            })
        } else {
            Err(ProxyAttemptError::Fatal(wrapped))
        };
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
                .with_context(|| format!("redirected to disallowed URL '{final_url}'"))
                .map_err(ProxyAttemptError::Fatal)?;
                if req.is_https && !final_parsed.is_https {
                    return Err(ProxyAttemptError::Fatal(anyhow::anyhow!(
                        "refusing HTTPS-to-HTTP downgrade redirect to '{final_url}'"
                    )));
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
    .context("WinHttpQueryHeaders(STATUS_CODE) failed")
    .map_err(ProxyAttemptError::Fatal)?;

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

    if let Some(cb) = on_meta.take() {
        cb(&meta).map_err(ProxyAttemptError::Fatal)?;
    }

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
        .context("WinHttpSetTimeouts(streaming) failed")
        .map_err(ProxyAttemptError::Fatal)?;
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
            return Err(ProxyAttemptError::Fatal(
                anyhow::Error::from(err).context("WinHttpQueryDataAvailable failed"),
            ));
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
            return Err(ProxyAttemptError::Fatal(
                anyhow::Error::from(err).context("WinHttpReadData failed"),
            ));
        }
        if read == 0 {
            break;
        }
        if !on_chunk(&buf[..read as usize]).map_err(ProxyAttemptError::Fatal)? {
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

    #[test]
    fn sanitize_ie_proxy_server_strips_socks_and_normalizes_http_schemes() {
        // Clash / Mihomo / v2rayN mixed proxy string: strip socks=, preserve http/https.
        assert_eq!(
            sanitize_ie_proxy_server(
                "http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891"
            )
            .as_deref(),
            Some("http=127.0.0.1:7890;https=127.0.0.1:7890")
        );
        assert_eq!(
            sanitize_ie_proxy_server(
                "http=http://127.0.0.1:7890/;https=https://127.0.0.1:7890/;ftp=127.0.0.1:7892"
            )
            .as_deref(),
            Some("http=127.0.0.1:7890;https=127.0.0.1:7890")
        );
        // Bare host:port proxy applies cleanly to both HTTP and HTTPS.
        assert_eq!(
            sanitize_ie_proxy_server("http://127.0.0.1:7890/").as_deref(),
            Some("127.0.0.1:7890")
        );
        assert_eq!(
            sanitize_ie_proxy_server("127.0.0.1:7890").as_deref(),
            Some("127.0.0.1:7890")
        );
        // SOCKS-only or credential-embedded proxies return None so WinHTTP falls back cleanly.
        assert_eq!(sanitize_ie_proxy_server("socks=127.0.0.1:10808"), None);
        assert_eq!(sanitize_ie_proxy_server("socks5://127.0.0.1:10808"), None);
        assert_eq!(
            sanitize_ie_proxy_server("http://user:pass@proxy.local:8080"),
            None
        );
        assert_eq!(sanitize_ie_proxy_server("   "), None);
    }

    #[test]
    fn env_proxy_and_no_proxy_bypass_loopback_and_domain_rules() {
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.42"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("LOCALHOST"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("api.github.com"));

        assert!(host_matches_no_proxy("api.internal.corp", ".internal.corp"));
        assert!(host_matches_no_proxy(
            "api.internal.corp",
            "*.internal.corp"
        ));
        assert!(host_matches_no_proxy("intranet", "<local>"));
        assert!(!host_matches_no_proxy("api.github.com", "<local>;.corp"));
        assert!(host_matches_no_proxy("proxy.local", "proxy.local:8080"));

        let env = |k: &str| -> Option<String> {
            match k {
                "HTTPS_PROXY" => Some("http://127.0.0.1:7890/".to_string()),
                "HTTP_PROXY" => Some("http://127.0.0.1:7891".to_string()),
                "NO_PROXY" => Some("localhost,127.0.0.1,.corp.local".to_string()),
                _ => None,
            }
        };
        assert_eq!(
            parse_env_proxy(true, "api.github.com", env).as_deref(),
            Some("127.0.0.1:7890")
        );
        assert_eq!(
            parse_env_proxy(false, "example.com", env).as_deref(),
            Some("127.0.0.1:7891")
        );
        // Loopback & NO_PROXY hosts must never route through an outbound proxy.
        assert_eq!(parse_env_proxy(true, "127.0.0.1", env), None);
        assert_eq!(parse_env_proxy(false, "localhost", env), None);
        assert_eq!(parse_env_proxy(true, "git.corp.local", env), None);
    }

    #[test]
    fn build_proxy_attempts_orders_sanitized_proxy_and_always_appends_direct_fallback() {
        // 1. Loopback always strictly direct.
        assert_eq!(
            build_proxy_attempts(
                "127.0.0.1",
                false,
                Some(&IeProxySnapshot {
                    proxy: Some("127.0.0.1:7890".to_string()),
                    ..IeProxySnapshot::default()
                }),
                Some("http://127.0.0.1:7890")
            ),
            vec![ProxyStrategy::DirectNoProxy]
        );

        // 2. Clash mixed IE proxy (with socks=) -> sanitized NamedProxy first, DirectNoProxy fallback.
        let clash_ie = IeProxySnapshot {
            auto_detect: false,
            auto_config_url: None,
            proxy: Some(
                "http=127.0.0.1:7890;https=127.0.0.1:7890;socks=127.0.0.1:7891".to_string(),
            ),
            proxy_bypass: Some("localhost;127.*;<local>".to_string()),
        };
        assert_eq!(
            build_proxy_attempts("api.github.com", true, Some(&clash_ie), None),
            vec![
                ProxyStrategy::NamedProxy {
                    proxy: "http=127.0.0.1:7890;https=127.0.0.1:7890".to_string(),
                    bypass: Some("localhost;127.*;<local>".to_string()),
                },
                ProxyStrategy::DirectNoProxy,
            ]
        );

        // 3. SOCKS-only IE proxy -> skips broken SOCKS, goes straight to DirectNoProxy.
        let socks_only = IeProxySnapshot {
            proxy: Some("socks=127.0.0.1:10808".to_string()),
            ..IeProxySnapshot::default()
        };
        assert_eq!(
            build_proxy_attempts("api.github.com", true, Some(&socks_only), None),
            vec![ProxyStrategy::DirectNoProxy]
        );

        // 4. PAC / AutoDetect -> AutomaticProxy then DirectNoProxy.
        let pac_ie = IeProxySnapshot {
            auto_detect: true,
            auto_config_url: Some("http://pac.corp.local/proxy.pac".to_string()),
            proxy: None,
            proxy_bypass: None,
        };
        assert_eq!(
            build_proxy_attempts("api.github.com", true, Some(&pac_ie), None),
            vec![ProxyStrategy::AutomaticProxy, ProxyStrategy::DirectNoProxy]
        );

        // 5. IE bypass match skips NamedProxy and uses DirectNoProxy cleanly.
        let bypass_ie = IeProxySnapshot {
            proxy: Some("127.0.0.1:7890".to_string()),
            proxy_bypass: Some("*.jsdelivr.net".to_string()),
            ..IeProxySnapshot::default()
        };
        assert_eq!(
            build_proxy_attempts("fastly.jsdelivr.net", true, Some(&bypass_ie), None),
            vec![ProxyStrategy::DirectNoProxy]
        );
    }

    #[test]
    fn retryable_proxy_hresult_covers_connect_errors_and_never_retries_tls_failures() {
        assert_eq!(winhttp_error_hresult(12029), 0x8007_2EFD);
        assert!(is_retryable_proxy_connect_hresult(0x8007_2EFD)); // CANNOT_CONNECT
        assert!(is_retryable_proxy_connect_hresult(0x8007_2EE7)); // NAME_NOT_RESOLVED
        assert!(is_retryable_proxy_connect_hresult(0x8007_2EE2)); // TIMEOUT
        assert!(is_retryable_proxy_connect_hresult(0x8007_2F78)); // INVALID_SERVER_RESPONSE
        assert!(is_retryable_proxy_connect_hresult(0x8007_2F92)); // AUTO_PROXY_SERVICE_ERROR
        // TLS security failure (12175 = 0x2F8F) MUST NEVER silently retry/bypass.
        assert!(!is_retryable_proxy_connect_hresult(winhttp_error_hresult(
            12175
        )));
    }

    #[cfg(windows)]
    #[test]
    fn winhttp_dead_proxy_0x80072efd_falls_back_to_direct_loopback_server() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        fn spawn_one_shot_http_server(body: &'static [u8]) -> (u16, std::thread::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback HTTP server");
            let port = listener.local_addr().unwrap().port();
            let handle = std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut req_buf = [0u8; 2048];
                    let _ = stream.read(&mut req_buf);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(body);
                    let _ = stream.flush();
                }
            });
            (port, handle)
        }

        // Allocate and immediately drop a loopback port to simulate a dead local proxy (0x80072EFD).
        let dead_port = {
            let l = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral dead port");
            l.local_addr().unwrap().port()
        };

        // Use a non-loopback RFC 2606 `.invalid` host so Windows WinHTTP genuinely routes through
        // `WINHTTP_ACCESS_TYPE_NAMED_PROXY` (WinHTTP implicitly bypasses literal `127.0.0.1`).
        let proxied_req = WinHttpRequest {
            method: "GET",
            host: "dead-proxy-probe.invalid",
            port: 80,
            path: "/windows-prerelease.json",
            is_https: false,
            user_agent: "LumenTest/1.0",
            headers: &[],
            body: None,
            timeouts: WinHttpTimeouts::FAST_PROBE,
            streaming_receive_ms: None,
            redirect_policy: RedirectPolicy::Disallow,
            allow_loopback_http: true,
        };
        let cancel = AtomicBool::new(false);

        // 1. Dead proxy alone fails with WinHTTP 0x80072EFD (ERROR_WINHTTP_CANNOT_CONNECT).
        let dead_only = [ProxyStrategy::NamedProxy {
            proxy: format!("127.0.0.1:{dead_port}"),
            bypass: None,
        }];
        let dead_err = send_request_stream_with_proxy_attempts(
            &proxied_req,
            &cancel,
            &dead_only,
            |_| Ok(()),
            |_| Ok(true),
        )
        .expect_err("dead proxy without fallback must fail");
        let dead_err_str = format!("{dead_err:#}");
        assert!(
            dead_err_str.contains("WinHttpSendRequest failed")
                && dead_err_str.to_ascii_uppercase().contains("0X80072EFD"),
            "expected WinHttpSendRequest 0x80072EFD failure, got: {dead_err_str}"
        );

        // 2. Dead proxy -> live loopback HTTP proxy recovers seamlessly from 0x80072EFD to HTTP 200.
        let (live_proxy_port, proxy_thread) =
            spawn_one_shot_http_server(br#"{"ok":true,"fallback":"recovered"}"#);
        let fallback_to_live = [
            ProxyStrategy::NamedProxy {
                proxy: format!("127.0.0.1:{dead_port}"),
                bypass: None,
            },
            ProxyStrategy::NamedProxy {
                proxy: format!("127.0.0.1:{live_proxy_port}"),
                bypass: None,
            },
        ];
        let mut received = Vec::new();
        let meta = send_request_stream_with_proxy_attempts(
            &proxied_req,
            &cancel,
            &fallback_to_live,
            |m| {
                assert_eq!(m.status, 200);
                Ok(())
            },
            |chunk| {
                received.extend_from_slice(chunk);
                Ok(true)
            },
        )
        .expect("dead proxy should fall back cleanly to next strategy and return HTTP 200");
        assert_eq!(meta.status, 200);
        assert_eq!(received, br#"{"ok":true,"fallback":"recovered"}"#);
        let _ = proxy_thread.join();

        // 3. Dead proxy -> DirectNoProxy proves retry transitions out of 0x80072EFD to direct DNS (0x80072EE7).
        let fallback_to_direct = [
            ProxyStrategy::NamedProxy {
                proxy: format!("127.0.0.1:{dead_port}"),
                bypass: None,
            },
            ProxyStrategy::DirectNoProxy,
        ];
        let direct_err = send_request_stream_with_proxy_attempts(
            &proxied_req,
            &cancel,
            &fallback_to_direct,
            |_| Ok(()),
            |_| Ok(true),
        )
        .expect_err("direct attempt to .invalid must fail with DNS resolution error");
        let direct_err_str = format!("{direct_err:#}");
        assert!(
            direct_err_str.contains("across 2 proxy attempts")
                && direct_err_str.contains("direct:")
                && direct_err_str.to_ascii_uppercase().contains("0X80072EFD"),
            "expected multi-attempt diagnostic showing dead proxy (0x80072EFD) -> direct retry, got: {direct_err_str}"
        );

        // 4. Default send_request_stream on loopback 127.0.0.1 goes direct and returns HTTP 200.
        let (direct_port, direct_thread) =
            spawn_one_shot_http_server(br#"{"ok":true,"fallback":"direct"}"#);
        let loopback_req = WinHttpRequest {
            host: "127.0.0.1",
            port: direct_port,
            ..proxied_req
        };
        let mut direct_body = Vec::new();
        let direct_meta = send_request_stream(
            &loopback_req,
            &cancel,
            |m| {
                assert_eq!(m.status, 200);
                Ok(())
            },
            |chunk| {
                direct_body.extend_from_slice(chunk);
                Ok(true)
            },
        )
        .expect("loopback send_request_stream must succeed directly");
        assert_eq!(direct_meta.status, 200);
        assert_eq!(direct_body, br#"{"ok":true,"fallback":"direct"}"#);
        let _ = direct_thread.join();
    }

    #[test]
    fn private_lan_and_mdns_hosts_always_bypass_winhttp_proxy() {
        let ie = IeProxySnapshot {
            auto_detect: true,
            auto_config_url: Some("http://pac.example.com/proxy.pac".to_string()),
            proxy: Some("http=127.0.0.1:7890;https=127.0.0.1:7890".to_string()),
            proxy_bypass: None,
        };
        let env = |k: &str| match k {
            "HTTP_PROXY" | "HTTPS_PROXY" => Some("http://127.0.0.1:7890".to_string()),
            _ => None,
        };

        for host in [
            "127.0.0.1",
            "localhost",
            "[::1]",
            "10.0.0.8",
            "172.16.4.2",
            "192.168.1.50",
            "[fd12:3456::1]",
            "[fd7a:115c:a1e0::1]",
            "100.64.0.1",
            "100.127.255.254",
            "ollama.local",
            "home.tailnet.ts.net",
        ] {
            assert!(
                is_local_or_private_lan_host(host),
                "expected local/LAN: {host}"
            );
            assert_eq!(parse_env_proxy(false, host, env), None, "env proxy {host}");
            assert_eq!(
                parse_env_proxy(true, host, env),
                None,
                "env https proxy {host}"
            );
            assert_eq!(
                build_proxy_attempts(host, false, Some(&ie), Some("127.0.0.1:7890")),
                vec![ProxyStrategy::DirectNoProxy],
                "build_proxy_attempts must bypass proxy for {host}"
            );
        }

        // Public hosts, non-CGNAT neighbors, and link-local metadata must NOT bypass proxies.
        for host in [
            "api.openai.com",
            "8.8.8.8",
            "100.63.255.255",
            "100.128.0.0",
            "ts.net",
            "evil.ts.net.example.com",
            "169.254.169.254",
            "0.0.0.0",
        ] {
            assert!(
                !is_local_or_private_lan_host(host),
                "must NOT bypass proxy for {host}"
            );
            assert_eq!(
                parse_env_proxy(true, host, env).as_deref(),
                Some("127.0.0.1:7890"),
                "public host {host} should still honor proxy"
            );
        }
    }
}
