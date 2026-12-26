//! Pluggable HTTP streaming transport trait and loopback/remote hybrid router.

use crate::endpoint::LocalHttpPolicy;
use crate::loopback::LoopbackHttpPool;
use anyhow::{Result, bail};
use std::sync::{Arc, atomic::AtomicBool};
use std::time::Duration;

/// Default upper bound on buffered/streamed response body bytes (`4 MiB`).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// Default request timeout in seconds (`90s`).
pub const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 90;

/// HTTP method supported by [`HttpStreamRequest`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    #[default]
    Post,
}

impl HttpMethod {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
        }
    }
}

/// Request parameters for streaming or buffered HTTP execution.
#[derive(Clone, Debug)]
pub struct HttpStreamRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub timeout_secs: u64,
    pub timeout: Option<Duration>,
    pub max_response_bytes: usize,
    pub local_http_policy: LocalHttpPolicy,
}

impl HttpStreamRequest {
    pub fn post(url: impl Into<String>, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers,
            body,
            timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
            timeout: None,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            local_http_policy: LocalHttpPolicy::LoopbackOnly,
        }
    }

    pub fn get(url: impl Into<String>, headers: Vec<(String, String)>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers,
            body: Vec::new(),
            timeout_secs: DEFAULT_REQUEST_TIMEOUT_SECS,
            timeout: None,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
            local_http_policy: LocalHttpPolicy::LoopbackOnly,
        }
    }

    pub fn with_local_http_policy(mut self, policy: LocalHttpPolicy) -> Self {
        self.local_http_policy = policy;
        self
    }

    pub fn with_timeout_secs(mut self, timeout_secs: u64) -> Self {
        self.timeout_secs = timeout_secs;
        self.timeout = None;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self.timeout_secs = timeout.as_secs().max(1);
        self
    }

    pub fn effective_timeout(&self) -> Duration {
        self.timeout
            .filter(|d| !d.is_zero())
            .unwrap_or_else(|| Duration::from_secs(self.timeout_secs.max(1)))
    }

    pub fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes;
        self
    }
}

/// Metadata returned when an HTTP streaming call finishes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpStreamOutcome {
    pub status: u16,
    pub content_type: Option<String>,
    /// Sanitized text/HTML/JSON error snippet captured when `status` is non-2xx.
    pub error_body: Option<String>,
}

/// Complete buffered HTTP response returned by [`LoopbackHttpPool::send_request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Pluggable streaming HTTP transport (`URLSession` on macOS, `WinHTTP` on Windows,
/// [`crate::public_http::PublicHttpClient`] in headless CLI, or [`LoopbackHttpPool`]
/// for local `http://127.0.0.1` / `[::1]` / `localhost`).
pub trait HttpTransport: Send + Sync {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome>;
}

/// Routes local/LAN `http://` requests through [`LoopbackHttpPool`] and remote `https://`
/// requests to an optional remote transport (`URLSession`, `WinHTTP`, or
/// [`crate::public_http::PublicHttpClient`]).
pub struct HybridHttpTransport {
    loopback: Arc<LoopbackHttpPool>,
    remote: Option<Arc<dyn HttpTransport>>,
}

impl HybridHttpTransport {
    pub fn new(remote: Option<Arc<dyn HttpTransport>>) -> Self {
        Self {
            loopback: Arc::new(LoopbackHttpPool::default()),
            remote,
        }
    }

    /// Creates a [`HybridHttpTransport`] wired with [`crate::public_http::PublicHttpClient`]
    /// for pure-Rust `https://` requests in headless CLI environments.
    pub fn new_with_public_https() -> Result<Self> {
        Ok(Self::new(Some(Arc::new(
            crate::public_http::PublicHttpClient::new()?,
        ))))
    }

    pub fn with_pool(
        loopback: Arc<LoopbackHttpPool>,
        remote: Option<Arc<dyn HttpTransport>>,
    ) -> Self {
        Self { loopback, remote }
    }

    pub fn loopback_pool(&self) -> &LoopbackHttpPool {
        &self.loopback
    }
}

impl HttpTransport for HybridHttpTransport {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        let trimmed = req.url.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http://") {
            let policy = if self.loopback.policy().allows_private_lan()
                || req.local_http_policy.allows_private_lan()
            {
                LocalHttpPolicy::LoopbackAndPrivateLan
            } else {
                LocalHttpPolicy::LoopbackOnly
            };
            return self
                .loopback
                .post_stream_with_policy(req, policy, cancel, on_chunk);
        }
        if lower.starts_with("https://") {
            let Some(remote) = &self.remote else {
                bail!("HTTPS provider requires native host transport (URLSession / WinHTTP)");
            };
            return remote.post_stream(req, cancel, on_chunk);
        }
        bail!("unsupported provider URL scheme; use https:// or loopback http://");
    }
}
