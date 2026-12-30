//! Pure-std HTTP/1.1 keep-alive connection pool and concurrent passage batching helper.

use crate::model::Unencodable;
use anyhow::{Context, Result, ensure};
use std::{
    io,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

pub trait HttpStream: Sized {
    fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize>;
}

pub struct HttpPool<S> {
    idle: Mutex<Vec<S>>,
    max_idle: usize,
}

impl<S> HttpPool<S> {
    pub const fn new(max_idle: usize) -> Self {
        Self {
            idle: Mutex::new(Vec::new()),
            max_idle,
        }
    }

    pub fn pop(&self) -> Option<S> {
        self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop()
    }

    pub fn put(&self, stream: S) {
        let mut guard = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() < self.max_idle {
            guard.push(stream);
        }
    }

    pub fn clear(&self) {
        self.idle.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    #[cfg(test)]
    pub(crate) fn idle_len(&self) -> usize {
        self.idle.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

pub struct ResponseLimits {
    pub label: &'static str,
    pub max_headers: usize,
    pub max_body: usize,
    pub max_chunk_line: usize,
    pub max_trailers: usize,
    pub reject_redirects: bool,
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
            // macOS/Darwin returns ENOTCONN (os error 57) when writing to a
            // pooled Unix/TCP socket whose peer already closed the connection.
            | io::ErrorKind::NotConnected
    )
}

fn remaining(deadline: Instant, label: &str) -> io::Result<Duration> {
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

fn read_chunk<S: HttpStream>(
    stream: &mut S,
    buf: &mut [u8],
    deadline: Instant,
    label: &str,
) -> io::Result<usize> {
    loop {
        // macOS rejects socket options with EINVAL once the peer has hung up;
        // buffered reply bytes and EOF remain readable without blocking.
        match stream.set_read_timeout(Some(remaining(deadline, label)?)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        match stream.read_raw(buf) {
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            other => return other,
        }
    }
}

fn write_all_deadline<S: HttpStream>(
    stream: &mut S,
    mut data: &[u8],
    deadline: Instant,
    label: &str,
) -> io::Result<()> {
    while !data.is_empty() {
        match stream.set_write_timeout(Some(remaining(deadline, label)?)) {
            Err(err) if err.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        match stream.write_raw(data) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    format!("failed to write request to {label} endpoint"),
                ));
            }
            Ok(n) => data = &data[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

pub fn send_request<S: HttpStream>(
    pool: &HttpPool<S>,
    connect: impl Fn(Instant) -> Result<S>,
    request_bytes: &[u8],
    deadline: Instant,
    limits: &ResponseLimits,
) -> Result<(u16, Vec<u8>)> {
    if let Some(mut pooled) = pool.pop() {
        match send_once(&mut pooled, request_bytes, deadline, limits, true) {
            Ok((status, body, keep_alive)) => {
                if keep_alive {
                    pool.put(pooled);
                }
                return Ok((status, body));
            }
            Err(AttemptError::RetryableStale(_)) => {
                drop(pooled);
            }
            Err(AttemptError::Fatal(err)) => return Err(err),
        }
    }
    let mut fresh = connect(deadline)?;
    match send_once(&mut fresh, request_bytes, deadline, limits, false) {
        Ok((status, body, keep_alive)) => {
            if keep_alive {
                pool.put(fresh);
            }
            Ok((status, body))
        }
        Err(AttemptError::RetryableStale(err) | AttemptError::Fatal(err)) => Err(err),
    }
}

fn send_once<S: HttpStream>(
    stream: &mut S,
    request_bytes: &[u8],
    deadline: Instant,
    limits: &ResponseLimits,
    from_pool: bool,
) -> std::result::Result<(u16, Vec<u8>, bool), AttemptError> {
    if let Err(err) = write_all_deadline(stream, request_bytes, deadline, limits.label) {
        if from_pool && is_stale_io_error(&err) {
            return Err(AttemptError::RetryableStale(err.into()));
        }
        return Err(AttemptError::Fatal(err.into()));
    }
    read_http_response(stream, deadline, limits, from_pool)
}

fn read_http_response<S: HttpStream>(
    stream: &mut S,
    deadline: Instant,
    limits: &ResponseLimits,
    from_pool: bool,
) -> std::result::Result<(u16, Vec<u8>, bool), AttemptError> {
    let label = limits.label;
    let mut raw = Vec::new();
    let mut scratch = [0_u8; 8192];
    let mut allow_stale_retry = from_pool;
    for interim_count in 0..=4 {
        let header_end = loop {
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if raw.len() >= limits.max_headers {
                return Err(AttemptError::Fatal(anyhow::anyhow!(
                    "{label} response headers exceeded limit"
                )));
            }
            let n = match read_chunk(stream, &mut scratch, deadline, label) {
                Ok(n) => n,
                Err(err) => {
                    if allow_stale_retry && raw.is_empty() && is_stale_io_error(&err) {
                        return Err(AttemptError::RetryableStale(err.into()));
                    }
                    return Err(AttemptError::Fatal(err.into()));
                }
            };
            if n == 0 {
                let err = io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("unexpected EOF while reading {label} headers"),
                );
                if allow_stale_retry && raw.is_empty() {
                    return Err(AttemptError::RetryableStale(err.into()));
                }
                return Err(AttemptError::Fatal(err.into()));
            }
            raw.extend_from_slice(&scratch[..n]);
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
            return Ok((status, rest, false));
        }
        if (100..200).contains(&status) {
            if interim_count == 4 {
                return Err(AttemptError::Fatal(anyhow::anyhow!(
                    "{label} sent too many interim 1xx responses"
                )));
            }
            // After receiving an interim response block, the request was delivered
            // cleanly so never issue a duplicate stale retry on subsequent reads.
            allow_stale_retry = false;
            raw = rest;
            continue;
        }
        let (body, framing_reusable) = if is_chunked {
            let (body, clean_end) = read_chunked_body(stream, rest, deadline, limits)?;
            (body, clean_end && content_length.is_none())
        } else if let Some(expected) = content_length {
            let body = read_fixed_body(stream, rest, expected, deadline, limits)?;
            (body, true)
        } else if status == 204 || status == 304 {
            let clean = rest.is_empty();
            (rest, clean)
        } else {
            let body = read_eof_body(stream, rest, deadline, limits)?;
            (body, false)
        };

        let keep_alive =
            framing_reusable && !conn_close && (is_http_11 || (is_http_10 && conn_keep_alive));
        return Ok((status, body, keep_alive));
    }
    Err(AttemptError::Fatal(anyhow::anyhow!(
        "{label} sent too many interim 1xx responses"
    )))
}

fn read_fixed_body<S: HttpStream>(
    stream: &mut S,
    mut buf: Vec<u8>,
    expected: usize,
    deadline: Instant,
    limits: &ResponseLimits,
) -> Result<Vec<u8>> {
    let label = limits.label;
    ensure!(
        expected <= limits.max_body,
        "{label} response exceeded body cap"
    );
    ensure!(
        buf.len() <= expected,
        "{label} response body exceeded Content-Length"
    );
    let mut scratch = [0_u8; 8192];
    while buf.len() < expected {
        let want = (expected - buf.len()).min(scratch.len());
        let n = read_chunk(stream, &mut scratch[..want], deadline, label)?;
        ensure!(n > 0, "truncated {label} response body");
        buf.extend_from_slice(&scratch[..n]);
    }
    Ok(buf)
}

fn read_eof_body<S: HttpStream>(
    stream: &mut S,
    mut buf: Vec<u8>,
    deadline: Instant,
    limits: &ResponseLimits,
) -> Result<Vec<u8>> {
    let label = limits.label;
    ensure!(
        buf.len() <= limits.max_body,
        "{label} response exceeded body cap"
    );
    let mut scratch = [0_u8; 8192];
    loop {
        let n = read_chunk(stream, &mut scratch, deadline, label)?;
        if n == 0 {
            break;
        }
        ensure!(
            buf.len().saturating_add(n) <= limits.max_body,
            "{label} response exceeded body cap"
        );
        buf.extend_from_slice(&scratch[..n]);
    }
    Ok(buf)
}

fn read_chunked_body<S: HttpStream>(
    stream: &mut S,
    mut buf: Vec<u8>,
    deadline: Instant,
    limits: &ResponseLimits,
) -> Result<(Vec<u8>, bool)> {
    let label = limits.label;
    let mut cursor = 0usize;
    let mut decoded = Vec::new();
    let mut scratch = [0_u8; 8192];

    let read_more = |stream: &mut S, buf: &mut Vec<u8>, scratch: &mut [u8; 8192]| {
        let n = read_chunk(stream, scratch, deadline, label)?;
        if n > 0 {
            buf.extend_from_slice(&scratch[..n]);
        }
        Ok::<usize, anyhow::Error>(n)
    };

    loop {
        let line_end = loop {
            if let Some(rel) = buf[cursor..].windows(2).position(|w| w == b"\r\n") {
                break cursor + rel;
            }
            ensure!(
                buf.len() - cursor <= limits.max_chunk_line,
                "malformed chunked response size line"
            );
            let n = read_more(stream, &mut buf, &mut scratch)?;
            ensure!(n > 0, "unexpected EOF while reading chunk size");
        };
        let line = std::str::from_utf8(&buf[cursor..line_end])
            .context("chunk size line is not valid UTF-8")?;
        let hex = line.split(';').next().unwrap_or("").trim();
        ensure!(
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid chunked transfer size '{hex}'"
        );
        let size = usize::from_str_radix(hex, 16).context("chunk size overflow")?;
        cursor = line_end + 2;

        if size == 0 {
            let mut trailer_bytes = 0usize;
            loop {
                let trailer_end = loop {
                    if let Some(rel) = buf[cursor..].windows(2).position(|w| w == b"\r\n") {
                        break Some(cursor + rel);
                    }
                    ensure!(
                        trailer_bytes + (buf.len() - cursor) <= limits.max_trailers,
                        "chunked response trailers exceeded limit"
                    );
                    let n = read_more(stream, &mut buf, &mut scratch)?;
                    if n == 0 {
                        break None;
                    }
                };
                match trailer_end {
                    None => anyhow::bail!("truncated chunked response trailer"),
                    Some(end) if end == cursor => {
                        cursor = end + 2;
                        break;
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
            break;
        }

        ensure!(
            decoded.len().saturating_add(size) <= limits.max_body,
            "{label} chunked response exceeded body cap"
        );
        let need = size.checked_add(2).context("chunk size overflow")?;
        while buf.len() - cursor < need {
            let n = read_more(stream, &mut buf, &mut scratch)?;
            ensure!(n > 0, "truncated chunked response body");
        }
        decoded.extend_from_slice(&buf[cursor..cursor + size]);
        ensure!(
            &buf[cursor + size..cursor + size + 2] == b"\r\n",
            "missing CRLF after chunk payload"
        );
        cursor += need;

        if cursor >= 65_536 || cursor == buf.len() {
            buf.drain(..cursor);
            cursor = 0;
        }
    }

    Ok((decoded, cursor == buf.len()))
}

pub fn encode_passages_concurrent(
    texts: &[&str],
    max_batch: usize,
    max_batch_bytes: usize,
    max_concurrency: usize,
    encodable: impl Fn(&str) -> bool + Sync,
    embed_slice: impl Fn(&[&str]) -> Result<Vec<Vec<f32>>> + Sync,
) -> Result<Vec<Option<Vec<f32>>>> {
    let mut vectors = vec![None; texts.len()];
    let valid: Vec<usize> = (0..texts.len()).filter(|&i| encodable(texts[i])).collect();
    if valid.is_empty() {
        return Ok(vectors);
    }
    let mut groups: Vec<&[usize]> = Vec::new();
    let mut start = 0;
    while start < valid.len() {
        let mut end = start;
        let mut bytes = 0;
        while end < valid.len()
            && end - start < max_batch
            && (end == start || bytes + texts[valid[end]].len() <= max_batch_bytes)
        {
            bytes += texts[valid[end]].len();
            end += 1;
        }
        groups.push(&valid[start..end]);
        start = end;
    }
    let workers = groups.len().min(max_concurrency.max(1));
    if workers == 1 {
        for &group in &groups {
            let slice: Vec<&str> = group.iter().map(|&i| texts[i]).collect();
            for (&i, vector) in group.iter().zip(encode_bisect(&slice, &embed_slice)?) {
                vectors[i] = vector;
            }
        }
        return Ok(vectors);
    }

    type GroupVectors = Vec<Option<Vec<f32>>>;
    let next = AtomicUsize::new(0);
    let first_error: Mutex<Option<anyhow::Error>> = Mutex::new(None);
    let group_results: Mutex<Vec<Option<GroupVectors>>> = Mutex::new(vec![None; groups.len()]);
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    if first_error
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .is_some()
                    {
                        break;
                    }
                    let idx = next.fetch_add(1, Ordering::AcqRel);
                    if idx >= groups.len() {
                        break;
                    }
                    let group = groups[idx];
                    let slice: Vec<&str> = group.iter().map(|&i| texts[i]).collect();
                    match encode_bisect(&slice, &embed_slice) {
                        Ok(encoded) => {
                            group_results.lock().unwrap_or_else(|e| e.into_inner())[idx] =
                                Some(encoded);
                        }
                        Err(err) => {
                            let mut latch = first_error.lock().unwrap_or_else(|e| e.into_inner());
                            if latch.is_none() {
                                *latch = Some(err);
                            }
                            break;
                        }
                    }
                }
            });
        }
    });
    if let Some(err) = first_error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        return Err(err);
    }
    for (group, encoded) in groups.into_iter().zip(
        group_results
            .into_inner()
            .unwrap_or_else(|e| e.into_inner()),
    ) {
        if let Some(encoded) = encoded {
            for (&i, vector) in group.iter().zip(encoded) {
                vectors[i] = vector;
            }
        }
    }
    Ok(vectors)
}

fn encode_bisect(
    texts: &[&str],
    embed_slice: &(impl Fn(&[&str]) -> Result<Vec<Vec<f32>>> + Sync),
) -> Result<Vec<Option<Vec<f32>>>> {
    match embed_slice(texts) {
        Err(error) if error.is::<Unencodable>() && texts.len() == 1 => Ok(vec![None]),
        Err(error) if error.is::<Unencodable>() => {
            let mid = texts.len() / 2;
            let mut vectors = encode_bisect(&texts[..mid], embed_slice)?;
            vectors.extend(encode_bisect(&texts[mid..], embed_slice)?);
            Ok(vectors)
        }
        Ok(vectors) => Ok(vectors.into_iter().map(Some).collect()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod stale_retry_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeStream {
        fail_write_not_connected: bool,
        reply: Vec<u8>,
        cursor: usize,
    }

    impl HttpStream for FakeStream {
        fn set_read_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
            Ok(())
        }
        fn set_write_timeout(&self, _timeout: Option<Duration>) -> io::Result<()> {
            Ok(())
        }
        fn read_raw(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let rem = &self.reply[self.cursor..];
            let n = rem.len().min(buf.len());
            buf[..n].copy_from_slice(&rem[..n]);
            self.cursor += n;
            Ok(n)
        }
        fn write_raw(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.fail_write_not_connected {
                return Err(io::Error::from(io::ErrorKind::NotConnected));
            }
            Ok(buf.len())
        }
    }

    #[test]
    fn send_request_retries_fresh_socket_on_darwin_not_connected() {
        let pool = HttpPool::new(2);
        pool.put(FakeStream {
            fail_write_not_connected: true,
            reply: Vec::new(),
            cursor: 0,
        });
        let connects = AtomicUsize::new(0);
        let limits = ResponseLimits {
            label: "test",
            max_headers: 4096,
            max_body: 4096,
            max_chunk_line: 128,
            max_trailers: 128,
            reject_redirects: true,
        };
        let (status, body) = send_request(
            &pool,
            |_| {
                connects.fetch_add(1, Ordering::SeqCst);
                Ok(FakeStream {
                    fail_write_not_connected: false,
                    reply: b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_vec(),
                    cursor: 0,
                })
            },
            b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n",
            Instant::now() + Duration::from_secs(5),
            &limits,
        )
        .expect("pooled ENOTCONN must retry on a fresh connection");
        assert_eq!(status, 200);
        assert_eq!(body, b"ok");
        assert_eq!(connects.load(Ordering::SeqCst), 1);
    }
}
