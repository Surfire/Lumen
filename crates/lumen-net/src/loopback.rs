//! Pure-std HTTP/1.1 keep-alive connection pool for loopback (`127.0.0.1`, `[::1]`, `localhost`)
//! and opt-in private LAN endpoints, enforcing redirect refusal, resolved-IP guards, bounded
//! response caps, and strict chunked EOF trailer validation (`INV-48`).

use crate::endpoint::{
    LocalHttpPolicy, ParsedLoopback, is_local_or_private_lan_ip, parse_local_http_with_policy,
};
use crate::sse::sanitize_error_body;
use crate::transport::{
    DEFAULT_MAX_RESPONSE_BYTES, HttpMethod, HttpResponse, HttpStreamOutcome, HttpStreamRequest,
    HttpTransport,
};
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const READ_POLL_SLICE: Duration = Duration::from_millis(100);
const DEFAULT_IDLE_TTL: Duration = Duration::from_secs(60);
const MAX_ERROR_CAPTURE_BYTES: usize = 16 * 1024;
const MAX_INTERIM_RESPONSES: usize = 4;

/// Configurable protocol limits applied to every loopback HTTP/1.1 exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResponseLimits {
    pub label: &'static str,
    pub max_headers: usize,
    pub max_body: usize,
    pub max_chunk_line: usize,
    pub max_trailers: usize,
    pub reject_redirects: bool,
}

impl Default for ResponseLimits {
    fn default() -> Self {
        Self {
            label: "loopback",
            max_headers: 64 * 1024,
            max_body: DEFAULT_MAX_RESPONSE_BYTES,
            max_chunk_line: 4 * 1024,
            max_trailers: 16 * 1024,
            reject_redirects: true,
        }
    }
}

struct PooledConn {
    stream: TcpStream,
    peer_ip: IpAddr,
    returned_at: Instant,
}

/// Thread-safe HTTP/1.1 keep-alive connection pool for loopback and opt-in private LAN endpoints.
pub struct LoopbackHttpPool {
    idle: Mutex<HashMap<String, Vec<PooledConn>>>,
    max_idle_per_host: usize,
    idle_ttl: Duration,
    limits: ResponseLimits,
    policy: LocalHttpPolicy,
}

impl Default for LoopbackHttpPool {
    fn default() -> Self {
        Self::new(8, ResponseLimits::default())
    }
}

impl LoopbackHttpPool {
    pub fn new(max_idle_per_host: usize, limits: ResponseLimits) -> Self {
        Self::new_with_policy(max_idle_per_host, limits, LocalHttpPolicy::LoopbackOnly)
    }

    pub fn new_with_policy(
        max_idle_per_host: usize,
        limits: ResponseLimits,
        policy: LocalHttpPolicy,
    ) -> Self {
        Self {
            idle: Mutex::new(HashMap::new()),
            max_idle_per_host: max_idle_per_host.max(1),
            idle_ttl: DEFAULT_IDLE_TTL,
            limits,
            policy,
        }
    }

    pub fn with_policy(mut self, policy: LocalHttpPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn policy(&self) -> LocalHttpPolicy {
        self.policy
    }

    pub fn with_idle_ttl(mut self, ttl: Duration) -> Self {
        self.idle_ttl = ttl;
        self
    }

    pub fn limits(&self) -> &ResponseLimits {
        &self.limits
    }

    /// Returns the number of currently idle keep-alive sockets cached for `pool_key`.
    pub fn idle_count_for(&self, pool_key: &str) -> usize {
        let guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        guard.get(pool_key).map_or(0, Vec::len)
    }

    /// Returns total idle keep-alive sockets across all loopback/LAN authorities.
    pub fn total_idle(&self) -> usize {
        let guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        guard.values().map(Vec::len).sum()
    }

    /// Drops all idle connections from the pool.
    pub fn clear(&self) {
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }

    fn pop(&self, key: &str, policy: LocalHttpPolicy) -> Option<(TcpStream, IpAddr)> {
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        let list = guard.get_mut(key)?;
        let now = Instant::now();
        while let Some(conn) = list.pop() {
            if now.saturating_duration_since(conn.returned_at) <= self.idle_ttl
                && is_local_or_private_lan_ip(conn.peer_ip, policy)
            {
                if list.is_empty() {
                    guard.remove(key);
                }
                return Some((conn.stream, conn.peer_ip));
            }
        }
        guard.remove(key);
        None
    }

    fn put(&self, key: &str, stream: TcpStream, peer_ip: IpAddr) {
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        let list = guard.entry(key.to_owned()).or_default();
        if list.len() < self.max_idle_per_host {
            list.push(PooledConn {
                stream,
                peer_ip,
                returned_at: Instant::now(),
            });
        }
    }

    /// Executes a buffered local HTTP/1.1 request using the pool's configured [`LocalHttpPolicy`].
    pub fn send_request(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
    ) -> Result<HttpResponse> {
        self.send_request_with_policy(req, self.policy, cancel)
    }

    /// Executes a buffered local HTTP/1.1 request under an explicit [`LocalHttpPolicy`].
    pub fn send_request_with_policy(
        &self,
        req: &HttpStreamRequest,
        policy: LocalHttpPolicy,
        cancel: &AtomicBool,
    ) -> Result<HttpResponse> {
        let mut body = Vec::new();
        let outcome = self.post_stream_with_policy(req, policy, cancel, &mut |chunk| {
            body.extend_from_slice(chunk);
            Ok(true)
        })?;
        Ok(HttpResponse {
            status: outcome.status,
            content_type: outcome.content_type,
            body,
        })
    }

    /// Executes a streaming local HTTP/1.1 request under an explicit [`LocalHttpPolicy`],
    /// preserving redirect refusal and verifying every resolved IP against `policy`.
    pub fn post_stream_with_policy(
        &self,
        req: &HttpStreamRequest,
        policy: LocalHttpPolicy,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        let parsed = parse_local_http_with_policy(&req.url, policy)?;
        let limits = self.effective_limits(req);
        let wire = build_http11_request(req, &parsed)?;
        let deadline = Instant::now() + Duration::from_secs(req.timeout_secs.max(1));

        // Attempt once on a pooled keep-alive socket; retry on a fresh socket only when
        // the pooled socket was closed by the peer before delivering any response bytes.
        if let Some((mut pooled, peer_ip)) = self.pop(&parsed.pool_key, policy) {
            match execute_once(
                &mut pooled,
                &wire,
                deadline,
                &limits,
                true,
                cancel,
                on_chunk,
            ) {
                Ok((outcome, keep_alive)) => {
                    if keep_alive {
                        self.put(&parsed.pool_key, pooled, peer_ip);
                    }
                    return Ok(outcome);
                }
                Err(AttemptError::RetryableStale(_)) => {
                    drop(pooled);
                }
                Err(AttemptError::Fatal(err)) => return Err(err),
            }
        }

        let (mut fresh, peer_ip) = connect_local(&parsed, policy, deadline)?;
        match execute_once(
            &mut fresh, &wire, deadline, &limits, false, cancel, on_chunk,
        ) {
            Ok((outcome, keep_alive)) => {
                if keep_alive {
                    self.put(&parsed.pool_key, fresh, peer_ip);
                }
                Ok(outcome)
            }
            Err(AttemptError::RetryableStale(err) | AttemptError::Fatal(err)) => Err(err),
        }
    }

    fn effective_limits(&self, req: &HttpStreamRequest) -> ResponseLimits {
        let mut limits = self.limits.clone();
        if req.max_response_bytes > 0 {
            limits.max_body = req.max_response_bytes;
        }
        limits
    }
}

impl HttpTransport for LoopbackHttpPool {
    fn post_stream(
        &self,
        req: &HttpStreamRequest,
        cancel: &AtomicBool,
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
    ) -> Result<HttpStreamOutcome> {
        self.post_stream_with_policy(req, self.policy, cancel, on_chunk)
    }
}

enum AttemptError {
    RetryableStale(anyhow::Error),
    Fatal(anyhow::Error),
}

impl From<anyhow::Error> for AttemptError {
    fn from(err: anyhow::Error) -> Self {
        Self::Fatal(err)
    }
}

fn is_stale_io_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::UnexpectedEof
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            // macOS/Darwin returns ENOTCONN (os error 57) when writing to or
            // configuring a pooled Unix/TCP socket after the peer hung up.
            | io::ErrorKind::NotConnected
    )
}

fn connect_local(
    parsed: &ParsedLoopback,
    policy: LocalHttpPolicy,
    deadline: Instant,
) -> Result<(TcpStream, IpAddr)> {
    let mut last_err = None;
    for addr in &parsed.addrs {
        ensure!(
            is_local_or_private_lan_ip(addr.ip(), policy),
            "refusing HTTP connection target {} outside permitted policy",
            addr.ip()
        );
        let left = deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "local HTTP connect deadline elapsed");
        let timeout = left.min(CONNECT_TIMEOUT);
        match TcpStream::connect_timeout(addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok((stream, addr.ip()));
            }
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("failed to connect to local HTTP endpoint")))
}

fn build_http11_request(req: &HttpStreamRequest, parsed: &ParsedLoopback) -> Result<Vec<u8>> {
    let mut wire = Vec::with_capacity(256 + req.body.len());
    write!(
        wire,
        "{} {} HTTP/1.1\r\nHost: {}\r\n",
        req.method.as_str(),
        parsed.path,
        parsed.host_header
    )?;

    let mut has_connection = false;
    let mut has_content_length = false;
    for (k, v) in &req.headers {
        ensure!(
            !k.is_empty()
                && !k.bytes().any(|b| matches!(b, b'\r' | b'\n' | b':'))
                && !v.bytes().any(|b| matches!(b, b'\r' | b'\n')),
            "HTTP header contains disallowed characters"
        );
        if k.eq_ignore_ascii_case("host") {
            continue;
        }
        if k.eq_ignore_ascii_case("connection") {
            has_connection = true;
        }
        if k.eq_ignore_ascii_case("content-length") {
            has_content_length = true;
        }
        write!(wire, "{k}: {v}\r\n")?;
    }

    if !has_connection {
        wire.extend_from_slice(b"Connection: keep-alive\r\n");
    }
    if !has_content_length && (req.method == HttpMethod::Post || !req.body.is_empty()) {
        write!(wire, "Content-Length: {}\r\n", req.body.len())?;
    }
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(&req.body);
    Ok(wire)
}

fn remaining_timeout(deadline: Instant, label: &str) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            format!("{label} request deadline elapsed"),
        ))
    } else {
        Ok(left)
    }
}

fn write_all_deadline(
    stream: &mut TcpStream,
    mut data: &[u8],
    deadline: Instant,
    label: &str,
) -> io::Result<()> {
    while !data.is_empty() {
        let timeout = remaining_timeout(deadline, label)?;
        match stream.set_write_timeout(Some(timeout)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        match stream.write(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    format!("failed writing request to {label} endpoint"),
                ));
            }
            Ok(n) => data = &data[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

enum ReadPoll {
    Bytes(usize),
    Cancelled,
}

fn read_poll(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
    cancel: &AtomicBool,
    label: &str,
) -> io::Result<ReadPoll> {
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(ReadPoll::Cancelled);
        }
        let left = remaining_timeout(deadline, label)?;
        let slice = left.min(READ_POLL_SLICE);
        // macOS can return EINVAL on setsockopt after peer FIN while unread bytes remain buffered.
        match stream.set_read_timeout(Some(slice)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        match stream.read(buf) {
            Ok(n) => return Ok(ReadPoll::Bytes(n)),
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("{label} request deadline elapsed"),
                    ));
                }
                continue;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_once(
    stream: &mut TcpStream,
    wire: &[u8],
    deadline: Instant,
    limits: &ResponseLimits,
    from_pool: bool,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> std::result::Result<(HttpStreamOutcome, bool), AttemptError> {
    if let Err(err) = write_all_deadline(stream, wire, deadline, limits.label) {
        if from_pool && is_stale_io_error(&err) {
            return Err(AttemptError::RetryableStale(err.into()));
        }
        return Err(AttemptError::Fatal(err.into()));
    }

    let label = limits.label;
    let mut raw = Vec::new();
    let mut scratch = [0u8; 8192];
    let mut allow_stale_retry = from_pool;

    for interim_count in 0..=MAX_INTERIM_RESPONSES {
        let header_end = loop {
            if let Some(pos) = find_header_end(&raw) {
                break pos;
            }
            if raw.len() >= limits.max_headers {
                return Err(AttemptError::Fatal(anyhow::anyhow!(
                    "{label} response headers exceeded {} byte limit",
                    limits.max_headers
                )));
            }
            match read_poll(stream, &mut scratch, deadline, cancel, label) {
                Ok(ReadPoll::Cancelled) => {
                    return Ok((
                        HttpStreamOutcome {
                            status: 0,
                            content_type: None,
                            error_body: None,
                        },
                        false,
                    ));
                }
                Ok(ReadPoll::Bytes(0)) => {
                    let err = io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        format!("unexpected EOF while reading {label} headers"),
                    );
                    if allow_stale_retry && raw.is_empty() {
                        return Err(AttemptError::RetryableStale(err.into()));
                    }
                    return Err(AttemptError::Fatal(err.into()));
                }
                Ok(ReadPoll::Bytes(n)) => {
                    raw.extend_from_slice(&scratch[..n]);
                }
                Err(err) => {
                    if allow_stale_retry && raw.is_empty() && is_stale_io_error(&err) {
                        return Err(AttemptError::RetryableStale(err.into()));
                    }
                    return Err(AttemptError::Fatal(err.into()));
                }
            }
        };

        let header_str = std::str::from_utf8(&raw[..header_end])
            .with_context(|| format!("{label} response headers are not valid UTF-8"))?;
        let mut lines = header_str.split("\r\n");
        let status_line = lines
            .next()
            .with_context(|| format!("missing HTTP status line from {label} endpoint"))?;
        let mut status_parts = status_line.split_whitespace();
        let version = status_parts.next().unwrap_or_default();
        let is_http_11 = version == "HTTP/1.1";
        let is_http_10 = version == "HTTP/1.0";
        if !is_http_11 && !is_http_10 {
            return Err(AttemptError::Fatal(anyhow::anyhow!(
                "unsupported HTTP version '{version}' from {label} endpoint"
            )));
        }
        let status: u16 = status_parts
            .next()
            .with_context(|| format!("missing HTTP status code from {label} endpoint"))?
            .parse()
            .with_context(|| format!("invalid HTTP status code from {label} endpoint"))?;

        if limits.reject_redirects && (300..=399).contains(&status) {
            return Err(AttemptError::Fatal(anyhow::anyhow!(
                "{label} endpoint returned HTTP {status} redirect; redirects are rejected"
            )));
        }

        let mut is_chunked = false;
        let mut content_length: Option<usize> = None;
        let mut content_type: Option<String> = None;
        let mut conn_close = false;
        let mut conn_keep_alive = false;

        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let name = name.trim();
            let value = value.trim();
            if name.eq_ignore_ascii_case("transfer-encoding") {
                for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    if token.eq_ignore_ascii_case("chunked") {
                        is_chunked = true;
                    } else if !token.eq_ignore_ascii_case("identity") {
                        return Err(AttemptError::Fatal(anyhow::anyhow!(
                            "unsupported Transfer-Encoding '{token}' from {label} endpoint"
                        )));
                    }
                }
            } else if name.eq_ignore_ascii_case("content-length") {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(AttemptError::Fatal(anyhow::anyhow!(
                        "invalid Content-Length header '{value}'"
                    )));
                }
                let parsed: usize = value.parse().context("Content-Length overflow")?;
                if let Some(prev) = content_length
                    && prev != parsed
                {
                    return Err(AttemptError::Fatal(anyhow::anyhow!(
                        "conflicting Content-Length headers"
                    )));
                }
                content_length = Some(parsed);
            } else if name.eq_ignore_ascii_case("content-type") {
                content_type = Some(value.to_owned());
            } else if name.eq_ignore_ascii_case("connection") {
                for token in value.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                    if token.eq_ignore_ascii_case("close") {
                        conn_close = true;
                    } else if token.eq_ignore_ascii_case("keep-alive") {
                        conn_keep_alive = true;
                    }
                }
            }
        }

        let rest = raw.split_off(header_end + 4);
        if status == 101 {
            return Ok((
                HttpStreamOutcome {
                    status,
                    content_type,
                    error_body: None,
                },
                false,
            ));
        }
        if (100..200).contains(&status) {
            if interim_count == MAX_INTERIM_RESPONSES {
                return Err(AttemptError::Fatal(anyhow::anyhow!(
                    "{label} sent too many interim 1xx responses"
                )));
            }
            allow_stale_retry = false;
            raw = rest;
            continue;
        }

        let is_success = (200..300).contains(&status);
        let mut error_raw = Vec::new();
        let mut total_body_bytes = 0usize;
        let mut sink = |chunk: &[u8]| -> Result<bool> {
            total_body_bytes = total_body_bytes.saturating_add(chunk.len());
            ensure!(
                total_body_bytes <= limits.max_body,
                "{label} response exceeded {} byte body cap",
                limits.max_body
            );
            if !is_success {
                if error_raw.len() < MAX_ERROR_CAPTURE_BYTES {
                    let take = (MAX_ERROR_CAPTURE_BYTES - error_raw.len()).min(chunk.len());
                    error_raw.extend_from_slice(&chunk[..take]);
                }
                // Still deliver to caller for inspection if they wish, without letting SSE
                // parsers lose the error text.
                return on_chunk(chunk);
            }
            on_chunk(chunk)
        };

        let framing_reusable = if is_chunked {
            let clean_end = stream_chunked_body(stream, rest, deadline, limits, cancel, &mut sink)?;
            clean_end && content_length.is_none()
        } else if let Some(expected) = content_length {
            stream_fixed_body(stream, rest, expected, deadline, limits, cancel, &mut sink)?
        } else if status == 204 || status == 304 {
            rest.is_empty()
        } else {
            stream_eof_body(stream, rest, deadline, limits, cancel, &mut sink)?;
            false
        };

        let keep_alive = framing_reusable
            && !cancel.load(Ordering::Acquire)
            && !conn_close
            && (is_http_11 || (is_http_10 && conn_keep_alive));

        let error_body = if is_success {
            None
        } else {
            Some(sanitize_error_body(&error_raw))
        };

        return Ok((
            HttpStreamOutcome {
                status,
                content_type,
                error_body,
            },
            keep_alive,
        ));
    }

    Err(AttemptError::Fatal(anyhow::anyhow!(
        "{label} sent too many interim 1xx responses"
    )))
}

fn stream_fixed_body(
    stream: &mut TcpStream,
    buf: Vec<u8>,
    expected: usize,
    deadline: Instant,
    limits: &ResponseLimits,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    let label = limits.label;
    ensure!(
        expected <= limits.max_body,
        "{label} response exceeded {} byte body cap",
        limits.max_body
    );
    ensure!(
        buf.len() <= expected,
        "{label} response body exceeded Content-Length"
    );

    let mut received = buf.len();
    if !buf.is_empty() && !on_chunk(&buf)? {
        return Ok(false);
    }

    let mut scratch = [0u8; 8192];
    while received < expected {
        let want = (expected - received).min(scratch.len());
        match read_poll(stream, &mut scratch[..want], deadline, cancel, label)? {
            ReadPoll::Cancelled => return Ok(false),
            ReadPoll::Bytes(0) => bail!("truncated {label} response body"),
            ReadPoll::Bytes(n) => {
                received += n;
                if !on_chunk(&scratch[..n])? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

fn stream_eof_body(
    stream: &mut TcpStream,
    buf: Vec<u8>,
    deadline: Instant,
    limits: &ResponseLimits,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let label = limits.label;
    if !buf.is_empty() && !on_chunk(&buf)? {
        return Ok(());
    }
    let mut scratch = [0u8; 8192];
    loop {
        match read_poll(stream, &mut scratch, deadline, cancel, label)? {
            ReadPoll::Cancelled | ReadPoll::Bytes(0) => break,
            ReadPoll::Bytes(n) => {
                if !on_chunk(&scratch[..n])? {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Strictly decodes an HTTP/1.1 `Transfer-Encoding: chunked` body while streaming each
/// chunk payload incrementally to `on_chunk`.
///
/// Enforces `INV-48`: rejects EOF before the terminating `\r\n` after the `0`-length chunk
/// (including any optional trailer lines), missing chunk CRLF delimiters, malformed chunk
/// sizes, and oversized chunk lines/trailers/bodies.
fn stream_chunked_body(
    stream: &mut TcpStream,
    mut buf: Vec<u8>,
    deadline: Instant,
    limits: &ResponseLimits,
    cancel: &AtomicBool,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<bool>,
) -> Result<bool> {
    let label = limits.label;
    let mut cursor = 0usize;
    let mut decoded_total = 0usize;
    let mut scratch = [0u8; 8192];

    loop {
        // 1. Read chunk-size line terminated by CRLF.
        let line_end = loop {
            if let Some(rel) = find_crlf(&buf[cursor..]) {
                break cursor + rel;
            }
            ensure!(
                buf.len() - cursor <= limits.max_chunk_line,
                "malformed chunked response size line"
            );
            match read_poll(stream, &mut scratch, deadline, cancel, label)? {
                ReadPoll::Cancelled => return Ok(false),
                ReadPoll::Bytes(0) => bail!("unexpected EOF while reading chunk size"),
                ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
            }
        };

        let line = std::str::from_utf8(&buf[cursor..line_end])
            .context("chunk size line is not valid UTF-8")?;
        let hex = line.split(';').next().unwrap_or("").trim();
        ensure!(
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid chunked transfer size '{hex}'"
        );
        let chunk_size = usize::from_str_radix(hex, 16).context("chunk size overflow")?;
        cursor = line_end + 2;

        // 2. Terminating 0-length chunk: MUST validate trailer section through final empty CRLF (INV-48).
        if chunk_size == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let trailer_end = loop {
                    if let Some(rel) = find_crlf(&buf[cursor..]) {
                        break Some(cursor + rel);
                    }
                    ensure!(
                        trailer_bytes + (buf.len() - cursor) <= limits.max_trailers,
                        "chunked response trailers exceeded limit"
                    );
                    match read_poll(stream, &mut scratch, deadline, cancel, label)? {
                        ReadPoll::Cancelled => return Ok(false),
                        ReadPoll::Bytes(0) => break None,
                        ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
                    }
                };
                match trailer_end {
                    None => bail!("truncated chunked response trailer"),
                    Some(end) if end == cursor => {
                        cursor = end + 2;
                        return Ok(cursor == buf.len());
                    }
                    Some(end) => {
                        trailer_bytes += (end - cursor) + 2;
                        ensure!(
                            trailer_bytes <= limits.max_trailers,
                            "chunked response trailers exceeded limit"
                        );
                        cursor = end + 2;
                    }
                }
            }
        }

        decoded_total = decoded_total
            .checked_add(chunk_size)
            .context("chunked body length overflow")?;
        ensure!(
            decoded_total <= limits.max_body,
            "{label} chunked response exceeded {} byte body cap",
            limits.max_body
        );

        // 3. Stream chunk payload bytes as they arrive.
        let mut remaining = chunk_size;
        while remaining > 0 {
            if cursor < buf.len() {
                let avail = buf.len() - cursor;
                let take = avail.min(remaining);
                let slice = &buf[cursor..cursor + take];
                cursor += take;
                remaining -= take;
                if !on_chunk(slice)? {
                    return Ok(false);
                }
                if cursor >= 65_536 || cursor == buf.len() {
                    buf.drain(..cursor);
                    cursor = 0;
                }
                continue;
            }
            match read_poll(stream, &mut scratch, deadline, cancel, label)? {
                ReadPoll::Cancelled => return Ok(false),
                ReadPoll::Bytes(0) => bail!("truncated chunked response body"),
                ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
            }
        }

        // 4. Consume mandatory CRLF immediately following chunk payload.
        while buf.len() - cursor < 2 {
            match read_poll(stream, &mut scratch, deadline, cancel, label)? {
                ReadPoll::Cancelled => return Ok(false),
                ReadPoll::Bytes(0) => bail!("unexpected EOF waiting for chunk CRLF"),
                ReadPoll::Bytes(n) => buf.extend_from_slice(&scratch[..n]),
            }
        }
        ensure!(
            &buf[cursor..cursor + 2] == b"\r\n",
            "missing CRLF after chunk payload"
        );
        cursor += 2;

        if cursor >= 65_536 || cursor == buf.len() {
            buf.drain(..cursor);
            cursor = 0;
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

#[cfg(test)]
mod stale_tests {
    use super::*;

    #[test]
    fn darwin_not_connected_is_treated_as_stale_pooled_socket() {
        assert!(is_stale_io_error(&io::Error::from(
            io::ErrorKind::NotConnected
        )));
        assert!(!is_stale_io_error(&io::Error::from(
            io::ErrorKind::TimedOut
        )));
    }
}
